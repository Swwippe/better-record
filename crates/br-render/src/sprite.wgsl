
// A premultiplied image (the cursor) on the canvas.

@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;

struct Sprite {
    rect: vec4<f32>,
    canvas: vec2<f32>,
    opacity: f32,
    // Images averaged while the shutter is open.
    samples: f32,
    // Top-left of the canvas in the render target (framebuffer pixels).
    origin: vec2<f32>,
    // How far the image moves while the shutter is open.
    motion: vec2<f32>,
    // What the image covers once turned: `rect` when it is not.
    bounds: vec4<f32>,
    // Rows of the projective map from the canvas to the image before it was
    // turned; `w` of the first is 0 when it is not.
    to_flat: array<vec4<f32>, 3>,
}

@group(0) @binding(0) var<uniform> sprite: Sprite;

@vertex
fn vs_sprite(@builtin(vertex_index) i: u32) -> QuadOut {
    var rect = sprite.bounds;
    if sprite.samples > 1.0 {
        let reach = abs(sprite.motion) * 0.5;
        rect = vec4<f32>(rect.xy - reach, rect.zw + reach * 2.0);
    }
    return QuadOut(to_clip(quad_corner(i, rect), sprite.canvas));
}

@fragment
fn fs_sprite(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let p = frag.xy - sprite.origin;
    // Premultiplied linear texels: filtering cannot darken the edges.
    if sprite.samples <= 1.0 && sprite.to_flat[0].w == 0.0 {
        let uv = (p - sprite.rect.xy) / sprite.rect.zw;
        return textureSampleLevel(image, image_sampler, uv, 0.0) * sprite.opacity;
    }
    let count = max(i32(sprite.samples), 1);
    var sum = vec4<f32>(0.0);
    for (var i = 0; i < count; i++) {
        let shift = sprite.motion * ((f32(i) + 0.5) / f32(count) - 0.5);
        let q = vec3<f32>(p - shift, 1.0);
        let flat = vec2<f32>(dot(sprite.to_flat[0].xyz, q), dot(sprite.to_flat[1].xyz, q))
            / dot(sprite.to_flat[2].xyz, q);
        let uv = (flat - sprite.rect.xy) / sprite.rect.zw;
        if all(uv >= vec2<f32>(0.0)) && all(uv <= vec2<f32>(1.0)) {
            sum += textureSampleLevel(image, image_sampler, uv, 0.0);
        }
    }
    return sum / f32(count) * sprite.opacity;
}
