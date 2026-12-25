
// Background: a picture covering the canvas, centred, its overflow cut.

@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;

// The start of the uniform of `background.wgsl`.
struct Placement {
    canvas: vec2<f32>,
    direction: vec2<f32>,
    origin: vec2<f32>,
}

@group(0) @binding(0) var<uniform> placement: Placement;

@fragment
fn fs_wallpaper(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let canvas = placement.canvas;
    let size = vec2<f32>(textureDimensions(image));
    let shown = size * max(canvas.x / size.x, canvas.y / size.y);
    let uv = (frag.xy - placement.origin - canvas * 0.5) / shown + 0.5;
    return vec4<f32>(textureSample(image, image_sampler, uv).rgb, 1.0);
}
