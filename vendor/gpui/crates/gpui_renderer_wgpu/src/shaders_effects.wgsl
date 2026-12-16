// Blurs, drawn in passes of their own. Concatenated after `shaders_storage.wgsl`, so only
// backends with storage buffers draw them. The image being blurred is bound as `t_sprite`.

// --- blur passes --- //

// One pass over a region of an image: a 2x2 downsample or one axis of a Gaussian. The
// destination is drawn from texel (0, 0); the region starts at `src_origin` in the source.
struct BlurPass {
    dst_size: vec2<f32>,
    dst_texture_size: vec2<f32>,
    src_origin: vec2<i32>,
    src_size: vec2<i32>,
    direction: vec2<i32>,
    sigma: f32,
    radius: i32,
    // A bit per edge (left, top, right, bottom) whose reads past it are mirrored back into
    // the region, as browsers blur backdrops; past the others they're transparent.
    edges: u32,
    pad0: u32,
    pad1: u32,
    pad2: u32,
}

@group(1) @binding(0) var<storage, read> b_blur_pass: BlurPass;

@vertex
fn vs_blur_pass(@builtin(vertex_index) vertex_id: u32) -> @builtin(position) vec4<f32> {
    let unit_vertex = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
    let position = unit_vertex * b_blur_pass.dst_size / b_blur_pass.dst_texture_size;
    return vec4<f32>(position * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

// A texel of the region; outside it, a mirrored one, or transparent.
fn load_region(texel: vec2<i32>) -> vec4<f32> {
    let size = b_blur_pass.src_size;
    let edges = b_blur_pass.edges;
    let below = texel < vec2<i32>(0);
    let above = texel >= size;
    let mirror_below = vec2<bool>((edges & 1u) != 0u, (edges & 2u) != 0u);
    let mirror_above = vec2<bool>((edges & 4u) != 0u, (edges & 8u) != 0u);
    if (any(below & !mirror_below) || any(above & !mirror_above)) {
        return vec4<f32>(0.0);
    }
    var p = select(texel, -texel - 1, below);
    p = select(p, 2 * size - p - 1, above);
    p = clamp(p, vec2<i32>(0), size - 1);
    return textureLoad(t_sprite, b_blur_pass.src_origin + p, 0);
}

// Averages 2x2 texels with one bilinear sample at their shared corner. At an odd edge, the
// corner is pulled back to the last texel's center: a mirrored read, or close to it.
@fragment
fn fs_blur_downsample(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<f32>(b_blur_pass.src_size);
    let corner = min(2.0 * floor(position.xy) + 1.0, size - 0.5);
    let origin = vec2<f32>(b_blur_pass.src_origin);
    let texture_size = vec2<f32>(textureDimensions(t_sprite, 0));
    return textureSampleLevel(t_sprite, s_sprite, (origin + corner) / texture_size, 0.0);
}

@fragment
fn fs_blur_gaussian(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = vec2<i32>(floor(position.xy));
    let step = b_blur_pass.direction;
    let exponent = -0.5 / (b_blur_pass.sigma * b_blur_pass.sigma);
    var sum = load_region(texel);
    var total = 1.0;
    for (var i = 1; i <= b_blur_pass.radius; i++) {
        let weight = exp(f32(i * i) * exponent);
        sum += weight * (load_region(texel + i * step) + load_region(texel - i * step));
        total += 2.0 * weight;
    }
    return sum / total;
}

// --- blur composite --- //

// Draws a blurred image, held premultiplied at `level_scale` device pixels per texel from
// `region_origin`, within a rounded box.
struct BlurComposite {
    bounds: Bounds,
    content_mask: Bounds,
    corner_radii: Corners,
    transformation: TransformationMatrix,
    region_origin: vec2<f32>,
    region_size: vec2<f32>,
    level_scale: f32,
    opacity: f32,
}

@group(1) @binding(0) var<storage, read> b_blur_composite: BlurComposite;

struct BlurCompositeVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) local_position: vec2<f32>,
    @location(1) clip_distances: vec4<f32>,
    @location(2) @interpolate(flat) scale: vec2<f32>,
}

@vertex
fn vs_blur_composite(@builtin(vertex_index) vertex_id: u32) -> BlurCompositeVarying {
    let unit_vertex = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
    let composite = b_blur_composite;
    var vertex: TransformedVertex;
    if (is_projective(composite.transformation)) {
        vertex = projective_vertex(unit_vertex, composite.bounds, composite.content_mask,
            composite.transformation);
    } else {
        vertex = transformed_vertex(unit_vertex, composite.bounds, composite.content_mask,
            composite.transformation);
    }
    var out: BlurCompositeVarying;
    out.position = vertex.position;
    out.local_position = vertex.local_position;
    out.clip_distances = vertex.clip_distances;
    out.scale = vertex.scale;
    return out;
}

@fragment
fn fs_blur_composite(input: BlurCompositeVarying) -> @location(0) vec4<f32> {
    if (is_clipped(input.clip_distances)) {
        return vec4<f32>(0.0);
    }
    let composite = b_blur_composite;
    var bounds = scale_bounds(composite.bounds, input.scale);
    var corner_radii = corners_to_vec4(composite.corner_radii) * radius_scale(input.scale);
    var position = input.local_position;
    if (is_projective(composite.transformation)) {
        let scale = projective_scale(projection_matrix(composite.transformation),
            projection_row(composite.transformation), input.position.xy, position,
            rounded_rect_normal(position, bounds, corner_radii));
        position *= scale;
        bounds *= scale;
        corner_radii *= scale;
    }
    let distance = quad_sdf(position, Bounds(bounds.xy, bounds.zw),
        vec4_to_corners(corner_radii));
    let coverage = saturate(0.5 - distance) * composite.opacity;

    // Bilinear, within the centers of the image's outermost texels.
    let texel = (input.position.xy - composite.region_origin) / composite.level_scale;
    let clamped = clamp(texel, vec2<f32>(0.5), composite.region_size - 0.5);
    let texture_size = vec2<f32>(textureDimensions(t_sprite, 0));
    return textureSampleLevel(t_sprite, s_sprite, clamped / texture_size, 0.0) * coverage;
}
