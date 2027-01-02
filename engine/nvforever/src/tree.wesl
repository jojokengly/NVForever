// SpeedTree trees (tree.rs): vertex shader for the bark (TREE_BARK) and the leaf cards
// (TREE_LEAVES), used for the main pass and the prepass (depth, shadows) so both see the
// same motion.
//
// Leaf cards: each card's four vertices sit at the leaf's position; UV_1 holds the
// corner's offset in the card's plane (local units, x right, y up). The card is spread
// in the plane of the view, so it always faces the camera (and, in the shadow pass, the
// light).
//
// Distant tree billboards (TREE_BILLBOARD, treelod.rs): every vertex of a card sits at
// the tree's foot; UV_1 holds the corner's offset (x right, y up, game units). The card
// stands upright and turns about the vertical towards the camera (the view position, so
// each tree faces it on its own). The wind uniform is zero for them.
//
// Wind: the whole tree rocks along the wind, more the higher a point is; leaf cards also
// rustle (flutter and tilt), each with its own phase. Speeds come from the TREE record's
// rock and rustle speeds and strength from the weather's wind speed; amplitudes and the
// mapping to frequencies are chosen by eye (speedtree.md §6).
//
// The fragment shader (leaf cards and billboards, main pass) is Bevy's standard one with
// the sun's shadow taken outside the crown on leaf cards (NVF_CROWN_SHADOW) and
// soft cut-out edges where the view is multisampled (SOFT_EDGES; nvf_assets
// nif_material.rs `soft_edges`).

import bevy_pbr::{
    render::mesh_functions,
    render::mesh_view_bindings::view,
    render::view_transformations::position_world_to_clip,
};
import bevy_render::globals::Globals;
@if(PREPASS_PIPELINE) import bevy_pbr::prepass::io::{Vertex, VertexOutput};
@if(!PREPASS_PIPELINE) import bevy_pbr::render::forward_io::{Vertex, VertexOutput, FragmentOutput};
@if(!PREPASS_PIPELINE) import bevy_pbr::render::mesh_view_bindings::globals;
@if(!PREPASS_PIPELINE) import bevy_pbr::render::pbr_fragment::pbr_input_from_standard_material;
@if(!PREPASS_PIPELINE) import bevy_pbr::render::pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing};
@if(!PREPASS_PIPELINE) import bevy_pbr::render::mesh_view_bindings::lights;
@if(!PREPASS_PIPELINE && VISIBILITY_RANGE_DITHER) import bevy_pbr::render::pbr_functions::visibility_range_dither;
@if(PREPASS_PIPELINE && MOTION_VECTOR_PREPASS) import bevy_pbr::prepass::bindings::previous_view_uniforms;
// NVForever surface buffer, the general writer's encoding (#8634):
// bark/trunks (TREE_BARK) are solid; leaf cards and billboards are foliage.
@if(NVF_SURFACE_BUFFER && !PREPASS_PIPELINE && TREE_BARK) import nvf_assets::surface_buffer::{nvf_surface_0, nvf_surface_1, MARK_NONE, KIND_SOLID};
@if(NVF_SURFACE_BUFFER && !PREPASS_PIPELINE && !TREE_BARK) import nvf_assets::surface_buffer::{nvf_surface_0, nvf_surface_1, MARK_NONE, KIND_FOLIAGE};
// The prepass view bind group holds the globals at binding 1 (the main pass at 11).
@if(PREPASS_PIPELINE) @group(0) @binding(1) var<uniform> globals: Globals;

struct TreeWind {
    // xyz: wind direction (world, horizontal, unit); w: strength 0-1.
    wind: vec4<f32>,
    // x: replacement sway amplitude (TREE_BARK + VERTEX_UVS_B; unused on vanilla SpeedTrees);
    // y: rock angular speed; z: rustle angular speed (rad/s); w: tree height in local units.
    motion: vec4<f32>,
    previous_wind: vec4<f32>,
    change_frame: vec4<u32>,
    // Leaf cards: the crown sphere (local units: centre xyz, radius w) for the sun's
    // shadow (NVF_CROWN_SHADOW); zero elsewhere.
    crown: vec4<f32>,
    // [design] Codemod foliage shader FX uniforms (all zero on vanilla SpeedTree defaults,
    // yielding an exact whole-shader no-op):
    // - `foliage_fx_0`: (saturation, contrast, brightness, subsurface_backlight).
    //   `brightness > 0.001` activates fragment color grading & stylized shader-preset FX.
    foliage_fx_0: vec4<f32>,
    // [design] Codemod foliage shader FX 1: (reserved, wetness, bark_moss, rim_light).
    foliage_fx_1: vec4<f32>,
    // [design] Codemod foliage shader FX 2: (cel_bands, reserved, canopy_ao, reserved).
    foliage_fx_2: vec4<f32>,
    // [design] Codemod foliage impostor & gust: (impostor_grid, impostor_mode, reserved, gust_strength).
    // Vertex traveling gusts (`gust_strength > 0.001`) and billboard impostor atlas tiling
    // (`impostor_grid > 1.5`) activate independently of fragment grading (`foliage_fx_0.z`) so
    // live wind/gust tuning can drive vanilla SpeedTrees without enabling fragment grading.
    foliage_fx_3: vec4<f32>,
    // [design] Codemod foliage emissive & unlit: (emissive_r, emissive_g, emissive_b, unlit_flag).
    foliage_emissive: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> tree_wind: TreeWind;

// How far the top of the tree moves along the wind, as a fraction of its height, at
// full strength [tuned by eye].
const ROCK: f32 = 0.25;
// Leaf flutter along the wind (fraction of the card size) and tilt (radians) at full
// strength [tuned by eye].
const FLUTTER: f32 = 0.08;
const TILT: f32 = 0.35;

// World-space offset of a point `local` (game space, z up) of the tree placed by
// `world_from_local`.
fn rock(world_from_local: mat4x4<f32>, local: vec3<f32>, wind: vec4<f32>, time: f32) -> vec3<f32> {
    let origin = world_from_local[3].xyz;
    let scale = length(world_from_local[0].xyz);
    let height = max(tree_wind.motion.w, 1e-4);
    let h = clamp(local.z / height, 0.0, 1.5);
    // Each tree has its own phase, from where it stands.
    let phase = dot(origin.xz, vec2<f32>(0.0131, 0.0173));
    // Seconds since start-up (wraps after an hour: one jump in the motion per hour).
    let t = time * tree_wind.motion.y;
    // Leaning with the wind, plus two unrelated swings and optional codemod traveling gust wave.
    var swing = 0.5 + 0.35 * sin(t + phase) + 0.15 * sin(2.31 * t + 1.7 * phase);
    let gust_amp = tree_wind.foliage_fx_3.w;
    if gust_amp > 0.001 {
        let wave = dot(origin.xz, wind.xz) * 0.0045 - time * (0.45 + 0.35 * wind.w);
        let gust = 0.5 + 0.5 * sin(wave + 0.4 * sin(wave * 0.37));
        swing += gust * gust * gust_amp * 0.65;
    }
    return wind.xyz * (wind.w * ROCK * h * h * height * scale * swing);
}

// World-space wind offset for codemod replacement tree/flora meshes (TREE_BARK with baked
// UV_1 sway/tip weights: `sway_uv.x` = stiffness-shaped bend weight, `sway_uv.y` = canopy/tip
// rustle weight). `tree_wind.motion.x` controls sway amplitude (`0.0` = strictly stationary),
// `motion.y` drives primary rock speed, `motion.z` drives tip/canopy micro-flutter, and
// `foliage_fx_3.w` adds traveling gusts.
fn rock_replacement(
    world_from_local: mat4x4<f32>,
    local: vec3<f32>,
    sway_uv: vec2<f32>,
    wind: vec4<f32>,
    time: f32,
) -> vec3<f32> {
    let sway_amp = max(tree_wind.motion.x, 0.0);
    if sway_amp <= 1e-6 || wind.w <= 1e-6 {
        return vec3<f32>(0.0);
    }
    let origin = world_from_local[3].xyz;
    let scale = length(world_from_local[0].xyz);
    let height = max(tree_wind.motion.w, 1e-4);
    let bend = max(sway_uv.x, 0.0);
    let phase = dot(origin.xz, vec2<f32>(0.0131, 0.0173));
    let t = time * tree_wind.motion.y;
    var swing = 0.5 + 0.35 * sin(t + phase) + 0.15 * sin(2.31 * t + 1.7 * phase);
    let gust_amp = tree_wind.foliage_fx_3.w;
    if gust_amp > 0.001 {
        let wave = dot(origin.xz, wind.xz) * 0.0045 - time * (0.45 + 0.35 * wind.w);
        let gust = 0.5 + 0.5 * sin(wave + 0.4 * sin(wave * 0.37));
        swing += gust * gust * gust_amp * 0.65;
    }
    let primary = wind.xyz * (wind.w * sway_amp * bend * height * scale * swing);
    let tip = clamp(sway_uv.y, 0.0, 1.0);
    let v_phase = dot(local, vec3<f32>(0.173, 0.237, 0.311)) + phase;
    let rustle = sin(time * tree_wind.motion.z + v_phase);
    let cross_dir = vec3<f32>(-wind.z, 0.0, wind.x);
    let flutter = (wind.xyz * 0.65 + cross_dir * 0.35 + vec3<f32>(0.0, 0.25, 0.0))
        * (wind.w * sway_amp * 0.12 * tip * bend * height * scale * rustle);
    return primary + flutter;
}

@vertex
fn vertex(vertex: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let world_from_local = mesh_functions::get_world_from_local(vertex.instance_index);
    let base = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(vertex.position, 1.0)).xyz;
    var world = base;
    @if(TREE_BARK && VERTEX_UVS_B) {
        world += rock_replacement(world_from_local, vertex.position, vertex.uv_b, tree_wind.wind, globals.time);
    }
    @if(!TREE_BARK || !VERTEX_UVS_B) {
        world += rock(world_from_local, vertex.position, tree_wind.wind, globals.time);
    }

    // Bevy space: y is up. Right = up x (towards the camera, flattened).
    @if(TREE_BILLBOARD && VERTEX_UVS_B) let to_cam = view.world_position.xyz - base;
    @if(TREE_BILLBOARD && VERTEX_UVS_B) var flat = vec2<f32>(to_cam.x, to_cam.z);
    @if(TREE_BILLBOARD && VERTEX_UVS_B) var right = vec3<f32>(1.0, 0.0, 0.0);
    @if(TREE_BILLBOARD && VERTEX_UVS_B) if (dot(flat, flat) > 1e-6) {
        flat = normalize(flat);
        right = vec3<f32>(flat.y, 0.0, -flat.x);
    }
    @if(TREE_BILLBOARD && VERTEX_UVS_B) world += right * vertex.uv_b.x + vec3<f32>(0.0, vertex.uv_b.y, 0.0);
    @if(TREE_BILLBOARD && VERTEX_UVS_B) out.uv_b = vertex.uv_b;

    // Rustle: each card (all four corners share its position) gets its own phase.
    @if(TREE_LEAVES && VERTEX_UVS_B) let s = length(world_from_local[0].xyz);
    @if(TREE_LEAVES && VERTEX_UVS_B) let phase = dot(vertex.position, vec3<f32>(311.7, 173.3, 237.1));
    @if(TREE_LEAVES && VERTEX_UVS_B) let r = sin(globals.time * tree_wind.motion.z + phase);
    @if(TREE_LEAVES && VERTEX_UVS_B) let a = tree_wind.wind.w * TILT * r;
    @if(TREE_LEAVES && VERTEX_UVS_B) let c = cos(a);
    @if(TREE_LEAVES && VERTEX_UVS_B) let sn = sin(a);
    @if(TREE_LEAVES && VERTEX_UVS_B) let corner = vec2<f32>(c * vertex.uv_b.x - sn * vertex.uv_b.y, sn * vertex.uv_b.x + c * vertex.uv_b.y);
    @if(TREE_LEAVES && VERTEX_UVS_B) let size = length(vertex.uv_b);
    @if(TREE_LEAVES && VERTEX_UVS_B) let right = view.world_from_view[0].xyz;
    @if(TREE_LEAVES && VERTEX_UVS_B) let up = view.world_from_view[1].xyz;
    @if(TREE_LEAVES && VERTEX_UVS_B) world += (right * corner.x + up * corner.y) * s;
    @if(TREE_LEAVES && VERTEX_UVS_B) world += tree_wind.wind.xyz * (tree_wind.wind.w * FLUTTER * size * s * r);
    @if(TREE_LEAVES && VERTEX_UVS_B) out.uv_b = vertex.uv_b;

    out.world_position = vec4<f32>(world, 1.0);
    out.position = position_world_to_clip(world);
    @if(VERTEX_UVS_A) out.uv = vertex.uv;
    // [design] Multi-angle ring & octahedral impostor atlas tile selection on distant tree billboards.
    @if(TREE_BILLBOARD && VERTEX_UVS_A) {
        let grid = floor(tree_wind.foliage_fx_3.x + 0.5);
        if grid > 1.5 {
            let mode = floor(tree_wind.foliage_fx_3.y + 0.5);
            let dir = normalize(view.world_position.xyz - base + vec3<f32>(1e-5, 0.0, 0.0));
            var col = 0.0;
            var row = 0.0;
            if mode >= 1.5 {
                let abs_d = abs(dir);
                let l1 = max(abs_d.x + abs_d.y + abs_d.z, 1e-5);
                var oct = dir.xz / l1;
                if mode < 2.5 {
                    let dy = max(dir.y, 0.0);
                    let denom = max(abs(dir.x) + dy + abs(dir.z), 1e-5);
                    oct = vec2<f32>(dir.x + dir.z, dir.z - dir.x) / denom;
                } else if dir.y < 0.0 {
                    oct = (vec2<f32>(1.0) - abs(oct.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), oct >= vec2<f32>(0.0));
                }
                let uv_oct = clamp(oct * 0.5 + vec2<f32>(0.5), vec2<f32>(0.0), vec2<f32>(0.999));
                col = floor(uv_oct.x * grid);
                row = floor(uv_oct.y * grid);
            } else {
                let az = atan2(dir.x, dir.z);
                let az_u = fract(az / 6.28318530718 + 1.0);
                let elev = asin(clamp(dir.y, 0.0, 0.999)) / 1.57079632679;
                col = floor(az_u * grid) % grid;
                row = clamp(floor(elev * grid), 0.0, grid - 1.0);
            }
            let inv_grid = 1.0 / grid;
            out.uv = vec2<f32>((col + vertex.uv.x) * inv_grid, (row + vertex.uv.y) * inv_grid);
        }
    }
    @if(TREE_BARK && VERTEX_UVS_B) out.uv_b = vertex.uv_b;

    @if(PREPASS_PIPELINE && UNCLIPPED_DEPTH_ORTHO_EMULATION) out.unclipped_depth = out.position.z;
    @if(PREPASS_PIPELINE && UNCLIPPED_DEPTH_ORTHO_EMULATION) out.position.z = min(out.position.z, 1.0);
    @if(PREPASS_PIPELINE && NORMAL_PREPASS_OR_DEFERRED_PREPASS && VERTEX_NORMALS) out.world_normal = mesh_functions::mesh_normal_local_to_world(vertex.normal, vertex.instance_index);
    @if(PREPASS_PIPELINE && NORMAL_PREPASS_OR_DEFERRED_PREPASS && !VERTEX_NORMALS) out.world_normal = view.world_from_view[2].xyz;
    @if(PREPASS_PIPELINE && MOTION_VECTOR_PREPASS) {
        let previous_model = mesh_functions::get_previous_world_from_local(vertex.instance_index);
        let previous_base = mesh_functions::mesh_position_local_to_world(previous_model, vec4(vertex.position, 1.0)).xyz;
        let previous_time_unwrapped = globals.time - globals.delta_time;
        let previous_time = select(previous_time_unwrapped, previous_time_unwrapped + 3600.0, previous_time_unwrapped < 0.0);
        let wind = select(tree_wind.wind, tree_wind.previous_wind, globals.frame_count == tree_wind.change_frame.x);
        var previous_world = previous_base;
        @if(TREE_BARK && VERTEX_UVS_B) {
            previous_world += rock_replacement(previous_model, vertex.position, vertex.uv_b, wind, previous_time);
        }
        @if(!TREE_BARK || !VERTEX_UVS_B) {
            previous_world += rock(previous_model, vertex.position, wind, previous_time);
        }
        @if((TREE_BILLBOARD || TREE_LEAVES) && VERTEX_UVS_B) {
            let v = previous_view_uniforms.view_from_world;
            let rotation = transpose(mat3x3(v[0].xyz, v[1].xyz, v[2].xyz));
            @if(TREE_BILLBOARD) {
                let camera = -(rotation * v[3].xyz);
                let to_camera = camera - previous_base;
                var previous_flat = vec2(to_camera.x, to_camera.z);
                var previous_right = vec3(1.0, 0.0, 0.0);
                if dot(previous_flat, previous_flat) > 1e-6 {
                    previous_flat = normalize(previous_flat);
                    previous_right = vec3(previous_flat.y, 0.0, -previous_flat.x);
                }
                previous_world += previous_right * vertex.uv_b.x + vec3(0.0, vertex.uv_b.y, 0.0);
            }
            @if(TREE_LEAVES) {
                let scale = length(previous_model[0].xyz);
                let previous_phase = dot(vertex.position, vec3(311.7, 173.3, 237.1));
                let rustle = sin(previous_time * tree_wind.motion.z + previous_phase);
                let angle = wind.w * TILT * rustle;
                let previous_c = cos(angle);
                let previous_sn = sin(angle);
                let previous_corner = vec2(previous_c * vertex.uv_b.x - previous_sn * vertex.uv_b.y, previous_sn * vertex.uv_b.x + previous_c * vertex.uv_b.y);
                previous_world += (rotation[0] * previous_corner.x + rotation[1] * previous_corner.y) * scale;
                previous_world += wind.xyz * (wind.w * FLUTTER * length(vertex.uv_b) * scale * rustle);
            }
        }
        out.previous_world_position = vec4(previous_world, 1.0);
    }
    @if(!PREPASS_PIPELINE && VERTEX_NORMALS) {
        var wn = mesh_functions::mesh_normal_local_to_world(vertex.normal, vertex.instance_index);
        // Canopy shading (Physical lighting): a leaf card's normal bent out toward its
        // corners, so a card reads as part of a rounded clump [design, #3828's branch].
        @if(!PREPASS_PIPELINE && TREE_LEAVES && VERTEX_UVS_B && NVF_CANOPY) {
            wn = normalize(wn + (right * corner.x + up * corner.y) * (0.28 / max(size, 1.0)));
        }
        out.world_normal = wn;
    }

    @if(VERTEX_COLORS) out.color = vertex.color;
    @if(VERTEX_OUTPUT_INSTANCE_INDEX) out.instance_index = vertex.instance_index;
    @if(VISIBILITY_RANGE_DITHER) out.visibility_range_dither = mesh_functions::get_visibility_range_dither_level(
        vertex.instance_index, world_from_local[3]);
    return out;
}

@if(!PREPASS_PIPELINE) @fragment
fn fragment(
    in: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
    @if(!PREPASS_PIPELINE && VISIBILITY_RANGE_DITHER) visibility_range_dither(in.position, in.visibility_range_dither);
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    // The share of the pixel's samples the leaf covers: 1 at the cutoff and above, falling
    // to 0 within a pixel outside it.
    @if(!PREPASS_PIPELINE && SOFT_EDGES) let edge_alpha = pbr_input.material.base_color.a;
    @if(!PREPASS_PIPELINE && SOFT_EDGES) let edge = saturate((edge_alpha - pbr_input.material.alpha_cutoff) / max(fwidth(edge_alpha), 0.0001) + 1.0);
    @if(!PREPASS_PIPELINE && SOFT_EDGES) if edge <= 0.0 {
        discard;
    }
    @if(!PREPASS_PIPELINE && SOFT_EDGES) pbr_input.material.base_color.a = 1.0;
    // PREPASS_COVERAGE (nvf_assets `soft_edges`): the depth prepass wrote the card on the
    // samples it covers and the depth test is for equality: nothing to test here.
    @if(!PREPASS_PIPELINE && PREPASS_COVERAGE) pbr_input.material.base_color.a = 1.0;
    @if(!PREPASS_PIPELINE && !SOFT_EDGES && !PREPASS_COVERAGE) pbr_input.material.base_color = alpha_discard(pbr_input.material.flags, pbr_input.material.alpha_cutoff, pbr_input.material.base_color);
    // Leaf cards receive no shadows (tree.rs `spawn`); the sun's comes from where its ray
    // leaves the crown (vendored bevy_pbr pbr_functions.wesl, "crown shadow"), the crown
    // rocking with the tree.
    @if(!PREPASS_PIPELINE && NVF_CROWN_SHADOW) {
        let world_from_local = mesh_functions::get_world_from_local(in.instance_index);
        let crown = tree_wind.crown.xyz;
        let centre = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(crown, 1.0)).xyz
            + rock(world_from_local, crown, tree_wind.wind, globals.time);
        pbr_input.nvf_crown = vec4<f32>(centre, tree_wind.crown.w * length(world_from_local[0].xyz));
    }
    // [design] Codemod foliage fragment shader FX (active only when `foliage_fx_0.z > 0.001`,
    // keeping fragment shading bit-identical on vanilla SpeedTree materials where all FX
    // uniforms are zero; vertex gusts & billboard impostor tiling gate independently on
    // `foliage_fx_3.w` and `foliage_fx_3.x`).
    let fx_active = tree_wind.foliage_fx_0.z > 0.001;
    if fx_active {
        var c = pbr_input.material.base_color.rgb;
        // Saturation, contrast, brightness grading.
        let luma = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
        c = mix(vec3<f32>(luma), c, tree_wind.foliage_fx_0.x);
        c = max((c - vec3<f32>(0.5)) * tree_wind.foliage_fx_0.y + vec3<f32>(0.5), vec3<f32>(0.0));
        c *= tree_wind.foliage_fx_0.z;
        let n_up = saturate(pbr_input.N.y);
        // Upward-facing moss tint.
        let moss = tree_wind.foliage_fx_1.z;
        if moss > 0.001 {
            let moss_mask = smoothstep(0.15, 0.75, n_up) * moss;
            c = mix(c, c * vec3<f32>(0.58, 0.88, 0.48), saturate(moss_mask * 0.65));
        }
        // Surface wetness darkening & sheen.
        let wet = tree_wind.foliage_fx_1.y;
        if wet > 0.001 {
            c *= mix(1.0, 0.72, saturate(wet));
            pbr_input.material.perceptual_roughness =
                mix(pbr_input.material.perceptual_roughness, 0.24, saturate(wet * 0.85));
        }
        // Canopy interior AO.
        let cao = tree_wind.foliage_fx_2.z;
        if cao > 0.001 {
            c *= mix(1.0, 0.62 + 0.38 * n_up, saturate(cao));
        }
        pbr_input.material.base_color = vec4<f32>(c, pbr_input.material.base_color.a);
    }

    var out: FragmentOutput;
    if fx_active && tree_wind.foliage_emissive.w > 0.5 {
        // Stylized unlit shader graph path (Anime / Sakura / Ember presets).
        var lit_rgb = pbr_input.material.base_color.rgb * max(view.exposure, 0.15);
        let cel = tree_wind.foliage_fx_2.x;
        if lights.n_directional_lights > 0u {
            let sun = lights.directional_lights[0];
            let ndl = saturate(dot(pbr_input.N, sun.direction_to_light) * 0.5 + 0.5);
            let shade = select(0.55 + 0.55 * ndl, 0.45 + 0.65 * floor(ndl * cel + 0.5) / max(cel, 1.0), cel >= 2.0);
            lit_rgb *= shade;
        }
        lit_rgb += tree_wind.foliage_emissive.rgb;
        out.color = vec4<f32>(lit_rgb, pbr_input.material.base_color.a);
    } else {
        out.color = apply_pbr_lighting(pbr_input);
        if fx_active {
            // Optional stylized cel quantization on lit PBR.
            let cel = tree_wind.foliage_fx_2.x;
            if cel >= 2.0 {
                let lum = max(dot(out.color.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)), 1e-4);
                let q = floor(lum * cel + 0.5) / cel;
                out.color = vec4<f32>(out.color.rgb * (q / lum), out.color.a);
            }
            // Rim light & emissive glow.
            let rim_k = tree_wind.foliage_fx_1.w;
            if rim_k > 0.001 {
                let v_dir = normalize(view.world_position.xyz - in.world_position.xyz);
                let fresnel = pow(1.0 - saturate(abs(dot(pbr_input.N, v_dir))), 3.0);
                out.color = vec4<f32>(out.color.rgb + pbr_input.material.base_color.rgb * (fresnel * rim_k * 0.35), out.color.a);
            }
            // Subsurface backlight through sunlit foliage.
            if tree_wind.foliage_fx_0.w > 0.001 && lights.n_directional_lights > 0u {
                let sun = lights.directional_lights[0];
                let l_dir = sun.direction_to_light;
                let v_dir = normalize(view.world_position.xyz - in.world_position.xyz);
                let back = pow(saturate(dot(-l_dir, v_dir)), 2.6);
                let trans = (sun.color.rgb / 3.14159265) * view.exposure * (tree_wind.foliage_fx_0.w * 0.24 * back);
                out.color = vec4<f32>(out.color.rgb + pbr_input.material.base_color.rgb * min(trans, vec3<f32>(0.34)), out.color.a);
            }
            out.color = vec4<f32>(out.color.rgb + tree_wind.foliage_emissive.rgb, out.color.a);
        }
        // [design, #8634] NVForever surface buffer, the general writer (nvf_assets
        // surface_buffer.wesl): the normal and perceptual roughness the call above lit
        // with, mark 0, W 0; solid on bark/trunks (TREE_BARK), foliage on leaf cards
        // and billboards. Unlit stylized presets leave the buffer cleared (KIND_NONE).
        @if(NVF_SURFACE_BUFFER && !PREPASS_PIPELINE) {
            out.nvf_surface_0 = nvf_surface_0(pbr_input.N, pbr_input.material.perceptual_roughness, MARK_NONE);
            @if(TREE_BARK) out.nvf_surface_1 = nvf_surface_1(vec3(0.0), KIND_SOLID);
            @if(!TREE_BARK) out.nvf_surface_1 = nvf_surface_1(vec3(0.0), KIND_FOLIAGE);
        }
    }
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    @if(!PREPASS_PIPELINE && SOFT_EDGES) out.color.a = edge;
    return out;
}
