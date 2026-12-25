// Click animation: rings that grow and fade where the button was pressed.

struct Clicks {
    canvas: vec2<f32>,
    // Top-left of the canvas in the render target (framebuffer pixels).
    origin: vec2<f32>,
    // sRGB.
    color: vec4<f32>,
    // Centre, radius (middle of the line), line width.
    rings: array<vec4<f32>, 4>,
    opacity: vec4<f32>,
    // Opacity of the inside, in parts of the ring's.
    fill: vec4<f32>,
}

@group(0) @binding(0) var<uniform> clicks: Clicks;

@fragment
fn fs_clicks(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let p = frag.xy - clicks.origin;
    var through = 1.0;
    for (var i = 0u; i < 4u; i++) {
        let ring = clicks.rings[i];
        let d = distance(p, ring.xy) - ring.z;
        let line = clamp(0.5 - (abs(d) - ring.w * 0.5), 0.0, 1.0);
        let inside = clamp(0.5 - d, 0.0, 1.0) * clicks.fill[i];
        through *= 1.0 - max(line, inside) * clicks.opacity[i];
    }
    let a = 1.0 - through;
    return vec4<f32>(srgb_to_linear(clicks.color.rgb) * a, a);
}
