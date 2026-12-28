// Packs a frame into BT.709 limited-range yuv420p: the Y plane, then the quarter-size U and V
// planes, without padding. One invocation packs 8x2 pixels: two words of two rows of Y, and a
// word of U and of V. Integer math, so every GPU gives the same bytes.

@group(0) @binding(0) var frame: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> planes: array<u32>;

fn rgb(x: u32, y: u32) -> vec3<i32> {
    return vec3<i32>(round(textureLoad(frame, vec2<u32>(x, y), 0).rgb * 255.0));
}

fn luma(c: vec3<i32>) -> u32 {
    return u32(((dot(c, vec3<i32>(47, 157, 16)) + 128) >> 8u) + 16);
}

fn chroma(c: vec3<i32>, weights: vec3<i32>) -> u32 {
    return u32(((dot(c, weights) + 128) >> 8u) + 128);
}

@compute @workgroup_size(8, 8)
fn pack(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(frame);
    let at = id.xy * vec2<u32>(8u, 2u);
    if (at.x >= size.x || at.y >= size.y) {
        return;
    }
    var top = vec2<u32>(0u);
    var bottom = vec2<u32>(0u);
    var u = 0u;
    var v = 0u;
    for (var i = 0u; i < 4u; i++) {
        let x = at.x + i * 2u;
        let a = rgb(x, at.y);
        let b = rgb(x + 1u, at.y);
        let c = rgb(x, at.y + 1u);
        let d = rgb(x + 1u, at.y + 1u);
        let shift = (i & 1u) * 16u;
        top[i / 2u] |= (luma(a) | (luma(b) << 8u)) << shift;
        bottom[i / 2u] |= (luma(c) | (luma(d) << 8u)) << shift;
        let mean = (a + b + c + d + 2) >> vec3<u32>(2u);
        u |= chroma(mean, vec3<i32>(-26, -86, 112)) << (i * 8u);
        v |= chroma(mean, vec3<i32>(112, -102, -10)) << (i * 8u);
    }
    let row = size.x / 4u;
    let y_at = at.y * row + at.x / 4u;
    planes[y_at] = top.x;
    planes[y_at + 1u] = top.y;
    planes[y_at + row] = bottom.x;
    planes[y_at + row + 1u] = bottom.y;
    let y_len = row * size.y;
    let uv_at = y_len + at.y / 2u * (row / 2u) + at.x / 8u;
    planes[uv_at] = u;
    planes[uv_at + y_len / 4u] = v;
}
