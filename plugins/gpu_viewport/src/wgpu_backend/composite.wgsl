// The composite step of weighted blended order-independent transparency.

@group(0) @binding(0) var accumulation_texture: texture_2d<f32>;
@group(0) @binding(1) var revealage_texture: texture_2d<f32>;

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

// Blends the weighted average of the see-through surfaces over the opaque
// image, as much as they cover it.
@fragment
fn fs_composite(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(position.xy);
    let accumulation = textureLoad(accumulation_texture, pixel, 0);
    let revealage = textureLoad(revealage_texture, pixel, 0).r;
    if revealage >= 1.0 {
        discard;
    }
    let average = accumulation.rgb / max(accumulation.a, 1e-5);
    return vec4<f32>(average, 1.0 - revealage);
}
