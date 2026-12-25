// The compositor's layers. Every pass writes premultiplied, linear-light
// colour to an sRGB target: the GPU blends in linear light and encodes to
// sRGB on store. Positions are canvas pixels (y down).

// Shared by every pass: prepended to each module.

fn to_clip(p: vec2<f32>, canvas: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(p.x / canvas.x * 2.0 - 1.0, 1.0 - p.y / canvas.y * 2.0, 0.0, 1.0);
}

// Corner `i` (0..6, two triangles) of a rectangle.
fn quad_corner(i: u32, rect: vec4<f32>) -> vec2<f32> {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    return rect.xy + corners[i] * rect.zw;
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let low = c / 12.92;
    let high = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, c <= vec3<f32>(0.04045));
}

// Signed distance from `p` (relative to the box centre) to a box of half
// size `half` with corner radius `r`; negative inside.
fn sd_rounded_box(p: vec2<f32>, half: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - half + vec2<f32>(r);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

struct QuadOut {
    @builtin(position) position: vec4<f32>,
}

@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}
