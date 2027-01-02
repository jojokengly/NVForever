@group(0) @binding(0) var scene_tex: texture_2d<f32>;
@group(0) @binding(1) var field_tex: texture_2d<f32>;
@group(0) @binding(2) var menu_tex: texture_2d<f32>;
@group(0) @binding(3) var menu_sampler: sampler;

@group(0) @binding(4) var field_depth: texture_depth_2d;
@group(0) @binding(5) var menu_depth: texture_depth_2d;

@group(0) @binding(6) var detail_tex: texture_2d<f32>;

// The sharp and blurred taps must move together to avoid a second contour.
fn scene_detail(pixel: vec2<i32>, amount: f32) -> vec4<f32> {
    let soft = textureLoad(scene_tex, pixel, 0);
    let sharp = textureLoad(detail_tex, pixel, 0);
    return vec4<f32>(mix(soft.rgb, sharp.rgb, amount), soft.a);
}

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// Nearest full-resolution lookups, clamped at the frame edge. The processed
// background is never filtered a second time, even on steep relief.
@fragment
fn distort(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(pos.xy);
    let field = textureLoad(field_tex, pixel, 0);
    if field.a == 0.0 { return textureLoad(scene_tex, pixel, 0); }
    let size = vec2<i32>(textureDimensions(scene_tex));
    let shift = (field.rg * 255.0 - vec2<f32>(128.0)) * (f32(size.y) / 1536.0);
    let bent = clamp(pixel + vec2<i32>(round(shift)), vec2<i32>(0), size - vec2<i32>(1));
    let light = scene_detail(bent, 0.307);
    let lamp = vec3<f32>(1.4, 0.275, 0.012) * (2.0 * field.b);
    return vec4<f32>(light.rgb * field.a + lamp, light.a);
}

fn display_at(pixel: vec2<f32>) -> vec4<f32> {
    // The existing NIF screen writes the image-space exemption marker, 0.25.
    // Decode coverage here, then restore the marker for the grade after the draw.
    let uv = pixel / vec2<f32>(textureDimensions(scene_tex));
    let at = vec2<i32>(uv * vec2<f32>(textureDimensions(menu_depth)));
    // Both geometry passes write the same squeezed reverse-Z. Restore occlusion
    // across the two resolutions before adding the display or tinting the glass.
    if textureLoad(field_depth, vec2<i32>(pixel), 0) > textureLoad(menu_depth, at, 0) {
        return vec4<f32>(0.0);
    }
    let rgba = textureSampleLevel(menu_tex, menu_sampler, uv, 0.0);
    return vec4<f32>(rgba.rgb, min(1.0, rgba.a * 4.0));
}

@fragment
fn glass(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let display = display_at(pos.xy);
    if display.a < 0.5 { discard; }
    let scene = scene_detail(vec2<i32>(pos.xy), 0.23);
    let luma = dot(scene.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    let warm = mix(scene.rgb, luma * vec3<f32>(1.0, 0.98, 0.66), 0.76);
    let scan = 0.90 + 0.10 * sin(pos.y * 1.5707963);
    return vec4<f32>(warm * (0.48 * scan), 0.25);
}

@fragment
fn add_menu(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let display = display_at(pos.xy);
    if display.a < 0.5 { discard; }
    return display;
}
