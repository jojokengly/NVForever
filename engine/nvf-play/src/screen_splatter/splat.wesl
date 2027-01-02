// One blood splat on the screen (docs/spec-notes/screen-splatter.md §6). The blend multiplies
// what this returns with the picture under it: `under * (1 - alpha) + under * rgb`.
import bevy_ui_render::ui_vertex_output::UiVertexOutput;

// The original's rule holds for the shown (sRGB) values; the interface blends linear light.
const SHOWN: f32 = 2.2;

// x: the splat's opacity now; y: its red's tint at its place on the screen.
@group(1) @binding(0)
var<uniform> splat: vec4<f32>;
@group(1) @binding(1)
var picture: texture_2d<f32>;
@group(1) @binding(2)
var picture_sampler: sampler;

@fragment
fn fragment(in: UiVertexOutput) -> @location(0) vec4<f32> {
    // The original draws the atlas's cell turned by half a turn.
    let texel = textureSample(picture, picture_sampler, vec2<f32>(1.0) - in.uv);
    let alpha = clamp(texel.a * splat.x, 0.0, 1.0);
    let left = (1.0 - alpha) * (1.0 - alpha);
    let tint = alpha * splat.y * pow(texel.rgb, vec3<f32>(1.0 / SHOWN));
    let dark = pow(left, SHOWN);
    let kept = pow(min(vec3<f32>(left) + tint, vec3<f32>(1.0)), vec3<f32>(SHOWN));
    return vec4<f32>(kept - dark, 1.0 - dark);
}
