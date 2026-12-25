
// The magnifying glass: a picture already enlarged, bent at the rim as by a
// drop of glass. And the halving of a picture.

@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;

struct Lens {
    canvas: vec2<f32>,
    // Top-left of the canvas in the render target (framebuffer pixels).
    origin: vec2<f32>,
    centre: vec2<f32>,
    radius: f32,
    unused: f32,
}

@group(0) @binding(0) var<uniform> lens: Lens;

// How much further from the centre the glass looks at `r` (0 centre, 1 rim).
fn bend(r: f32) -> f32 {
    let t = clamp((r - 0.72) / 0.28, 0.0, 1.0);
    return 1.0 + 0.75 * t * t * t;
}

@fragment
fn fs_lens(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let away = frag.xy - lens.origin - lens.centre;
    let d = length(away);
    let r = d / lens.radius;
    let coverage = clamp(0.5 - (d - lens.radius), 0.0, 1.0);
    // A soft shadow around it, lower than the glass.
    let below = length(away - vec2<f32>(0.0, lens.radius * 0.05)) / lens.radius;
    let shadow = 0.42 * (1.0 - smoothstep(0.86, 1.3, below));
    if r > 1.35 {
        return vec4<f32>(0.0);
    }
    // Colours part a little at the rim.
    let edge = clamp((r - 0.8) / 0.2, 0.0, 1.0);
    let split = 0.012 * edge * edge;
    let k = bend(r);
    let at = (lens.centre + away * k) / lens.canvas;
    let out = away * k * split / lens.canvas;
    var color = vec3<f32>(
        textureSampleLevel(image, image_sampler, at + out, 0.0).r,
        textureSampleLevel(image, image_sampler, at, 0.0).g,
        textureSampleLevel(image, image_sampler, at - out, 0.0).b,
    );
    // Darker towards the rim, with light caught at the top left and a little
    // at the opposite side.
    color *= 1.0 - 0.28 * edge * edge * edge;
    let line = max(lens.radius * 0.012, 1.5);
    let rim = clamp(1.0 - abs(d - lens.radius + line) / line, 0.0, 1.0);
    let facing = dot(away / max(d, 1e-3), normalize(vec2<f32>(-0.6, -0.8)));
    let light = rim * (0.12 + 0.6 * pow(max(facing, 0.0), 2.0) + 0.25 * pow(max(-facing, 0.0), 3.0));
    color = mix(color, vec3<f32>(1.0), light);
    let a = coverage + shadow * (1.0 - coverage);
    return vec4<f32>(color * coverage, a);
}

// Each texel is the middle of four: one bilinear sample averages them.
@fragment
fn fs_halve(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(image));
    let target_size = max(floor(size * 0.5), vec2<f32>(1.0));
    return vec4<f32>(textureSampleLevel(image, image_sampler, frag.xy / target_size, 0.0).rgb, 1.0);
}
