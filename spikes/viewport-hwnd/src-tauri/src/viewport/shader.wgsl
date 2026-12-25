// Diagnostic pattern. Every element exposes a specific failure:
// - sweeping bar: stutter / dropped frames,
// - 1 physical px border: clipping or misplacement of the child window,
// - 1 px checkerboard: any DXGI stretch (it turns grey / moire when scaled).

struct Globals {
    size: vec2<f32>,
    time: f32,
    scale: f32,
};

@group(0) @binding(0) var<uniform> g: Globals;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let p = frag.xy;
    let uv = p / g.size;

    // Linear-space values; the surface format is sRGB.
    var c = mix(vec3<f32>(0.0030, 0.0032, 0.0045), vec3<f32>(0.0080, 0.0110, 0.0240), uv.y);

    let bar_w = 24.0 * g.scale;
    let bar_x = fract(g.time * 0.5) * (g.size.x + bar_w) - bar_w;
    if (p.x >= bar_x && p.x < bar_x + bar_w) {
        c = vec3<f32>(0.20, 0.25, 0.90);
    }

    let half = 48.0 * g.scale;
    let d = abs(p - g.size * 0.5);
    if (d.x < half && d.y < half) {
        let parity = (u32(p.x) + u32(p.y)) & 1u;
        c = select(vec3<f32>(0.0), vec3<f32>(1.0), parity == 1u);
    }

    if (p.x < 1.0 || p.y < 1.0 || p.x > g.size.x - 1.0 || p.y > g.size.y - 1.0) {
        c = vec3<f32>(1.0, 0.25, 0.02);
    }

    return vec4<f32>(c, 1.0);
}
