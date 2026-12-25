// NV12 (8-bit Y plane + half-resolution interleaved CbCr plane) to RGB.
// The colour matrix and range expansion come in `params.rows`:
// rgb = rows * (Y, Cb, Cr, 1), on the unorm values of the planes.

struct Params {
    rows: array<vec4<f32>, 3>,
    chroma_size: vec2<f32>,
    _pad: vec2<f32>,
}

@group(0) @binding(0) var luma: texture_2d<f32>;
@group(0) @binding(1) var chroma: texture_2d<f32>;
@group(0) @binding(2) var chroma_sampler: sampler;
@group(0) @binding(3) var<uniform> params: Params;

// One triangle covering the target.
@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let y = textureLoad(luma, vec2<i32>(p.xy), 0).r;
    // H.264 default chroma siting (chroma_sample_loc_type 0): each chroma
    // sample sits on the left luma column of its pair and halfway between
    // its two rows. In chroma texels: x = luma_x / 2 + 0.25, y = luma_y / 2.
    let at = vec2<f32>(p.x * 0.5 + 0.25, p.y * 0.5) / params.chroma_size;
    let c = textureSampleLevel(chroma, chroma_sampler, at, 0.0).rg;
    let v = vec4<f32>(y, c, 1.0);
    let rgb = vec3<f32>(dot(params.rows[0], v), dot(params.rows[1], v), dot(params.rows[2], v));
    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
