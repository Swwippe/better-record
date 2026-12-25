
// Background: a gradient (or one colour) over the whole canvas.

struct Background {
    canvas: vec2<f32>,
    // Unit vector of the gradient line (CSS angle: 0 deg points up).
    direction: vec2<f32>,
    // Top-left of the canvas in the render target (framebuffer pixels).
    origin: vec2<f32>,
    count: u32,
    _pad: u32,
    // sRGB colours (straight alpha ignored: the background is opaque).
    colors: array<vec4<f32>, 8>,
    positions: array<vec4<f32>, 2>,
}

@group(0) @binding(0) var<uniform> background: Background;

fn stop_position(i: u32) -> f32 {
    return background.positions[i / 4u][i % 4u];
}

@fragment
fn fs_background(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let p = frag.xy - background.origin;
    let c = background.canvas;
    let d = background.direction;
    // CSS gradient line: long enough for the corners to get the end colours.
    let line = abs(c.x * d.x) + abs(c.y * d.y);
    let t = clamp(dot(p - c * 0.5, d) / max(line, 1.0) + 0.5, 0.0, 1.0);
    var color = background.colors[0].rgb;
    for (var i = 1u; i < background.count; i++) {
        let a = stop_position(i - 1u);
        let b = stop_position(i);
        let k = clamp((t - a) / max(b - a, 1e-6), 0.0, 1.0);
        // Interpolated in sRGB, like CSS, then converted to linear light.
        color = select(color, mix(background.colors[i - 1u].rgb, background.colors[i].rgb, k), t >= a);
    }
    return vec4<f32>(srgb_to_linear(color), 1.0);
}
