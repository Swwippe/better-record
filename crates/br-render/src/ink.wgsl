// Lines drawn with the mouse: a rounded quad between each two points.

struct Ink {
    canvas: vec2<f32>,
    // Top-left of the canvas in the render target (framebuffer pixels).
    origin: vec2<f32>,
    // sRGB.
    color: vec4<f32>,
    // Place and width; no line comes from or goes to a point of width 0.
    points: array<vec4<f32>, 1000>,
}

@group(0) @binding(0) var<uniform> ink: Ink;

struct InkOut {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) from_to: vec4<f32>,
    @location(1) @interpolate(flat) half_width: f32,
}

@vertex
fn vs_ink(@builtin(vertex_index) i: u32) -> InkOut {
    let a = ink.points[i / 6u];
    let b = ink.points[i / 6u + 1u];
    var out: InkOut;
    out.from_to = vec4<f32>(a.xy, b.xy);
    out.half_width = max(a.z, b.z) * 0.5;
    if a.z <= 0.0 || b.z <= 0.0 {
        out.position = vec4<f32>(2.0, 2.0, 0.0, 1.0);
        return out;
    }
    let around = vec2<f32>(out.half_width + 1.0);
    let low = min(a.xy, b.xy) - around;
    let high = max(a.xy, b.xy) + around;
    out.position = to_clip(quad_corner(i % 6u, vec4<f32>(low, high - low)), ink.canvas);
    return out;
}

@fragment
fn fs_ink(in: InkOut) -> @location(0) vec4<f32> {
    let p = in.position.xy - ink.origin - in.from_to.xy;
    let along = in.from_to.zw - in.from_to.xy;
    let part = clamp(dot(p, along) / max(dot(along, along), 1e-6), 0.0, 1.0);
    let a = clamp(0.5 - (distance(p, along * part) - in.half_width), 0.0, 1.0) * ink.color.a;
    return vec4<f32>(srgb_to_linear(ink.color.rgb) * a, a);
}
