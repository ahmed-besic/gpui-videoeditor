// Blurs, drawn in passes of their own. Concatenated after `shaders_storage.wgsl`, so only
// backends with storage buffers draw them. The image being blurred is bound as `t_sprite`.

// --- blur passes --- //

// One pass over a region of an image: a 2x2 downsample or one axis of a Gaussian. The
// destination is drawn from `dst_origin`; the region starts at `src_origin` in the source.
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
    pad: u32,
    dst_origin: vec2<i32>,
}

@group(1) @binding(0) var<storage, read> b_blur_passes: array<BlurPass>;

struct BlurPassVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) pass_id: u32,
}

@vertex
fn vs_blur_pass(@builtin(vertex_index) vertex_id: u32, @builtin(instance_index) instance_id: u32) -> BlurPassVarying {
    let pass_data = b_blur_passes[instance_id];
    let unit_vertex = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
    let position = (vec2<f32>(pass_data.dst_origin) + unit_vertex * pass_data.dst_size) / pass_data.dst_texture_size;
    var out: BlurPassVarying;
    out.position = vec4<f32>(position * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    out.pass_id = instance_id;
    return out;
}

// A texel of the region; outside it, a mirrored one, or transparent.
fn load_region(pass_data: BlurPass, texel: vec2<i32>) -> vec4<f32> {
    let size = pass_data.src_size;
    let edges = pass_data.edges;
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
    return textureLoad(t_sprite, pass_data.src_origin + p, 0);
}

// Averages 2x2 texels with one bilinear sample at their shared corner. At an odd edge, the
// corner is pulled back to the last texel's center: a mirrored read, or close to it.
@fragment
fn fs_blur_downsample(input: BlurPassVarying) -> @location(0) vec4<f32> {
    let pass_data = b_blur_passes[input.pass_id];
    let local_pos = input.position.xy - vec2<f32>(pass_data.dst_origin);
    let size = vec2<f32>(pass_data.src_size);
    let corner = min(2.0 * floor(local_pos) + 1.0, size - 0.5);
    let origin = vec2<f32>(pass_data.src_origin);
    let texture_size = vec2<f32>(textureDimensions(t_sprite, 0));
    return textureSampleLevel(t_sprite, s_sprite, (origin + corner) / texture_size, 0.0);
}

@fragment
fn fs_blur_gaussian(input: BlurPassVarying) -> @location(0) vec4<f32> {
    let pass_data = b_blur_passes[input.pass_id];
    let texel = vec2<i32>(floor(input.position.xy)) - pass_data.dst_origin;
    let step = pass_data.direction;
    let exponent = -0.5 / (pass_data.sigma * pass_data.sigma);
    var sum = load_region(pass_data, texel);
    var total = 1.0;
    for (var i = 1; i <= pass_data.radius; i++) {
        let weight = exp(f32(i * i) * exponent);
        sum += weight * (load_region(pass_data, texel + i * step) + load_region(pass_data, texel - i * step));
        total += 2.0 * weight;
    }
    return sum / total;
}

// --- blur composite --- //

// Draws a blurred image, held premultiplied at `level_scale` device pixels per texel from
// `region_origin` (stored at `atlas_origin` in `t_sprite`), within a rounded box, recolored by
// `color_filter` (`ColorFilter::amounts`; the default changes nothing).
struct BlurComposite {
    bounds: Bounds,
    content_mask: Bounds,
    corner_radii: Corners,
    transformation: TransformationMatrix,
    region_origin: vec2<f32>,
    region_size: vec2<f32>,
    level_scale: f32,
    opacity: f32,
    atlas_origin: vec2<f32>,
    color_filter: vec4<f32>,
}

@group(1) @binding(0) var<storage, read> b_blur_composites: array<BlurComposite>;

struct BlurCompositeVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) local_position: vec2<f32>,
    @location(1) clip_distances: vec4<f32>,
    @location(2) @interpolate(flat) scale: vec2<f32>,
    @location(3) @interpolate(flat) composite_id: u32,
}

@vertex
fn vs_blur_composite(@builtin(vertex_index) vertex_id: u32, @builtin(instance_index) instance_id: u32) -> BlurCompositeVarying {
    let unit_vertex = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
    let composite = b_blur_composites[instance_id];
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
    out.composite_id = instance_id;
    return out;
}

@fragment
fn fs_blur_composite(input: BlurCompositeVarying) -> @location(0) vec4<f32> {
    return blur_composite_color(input);
}

// The first of multiply's two draws: it scales the backdrop by `1 - alpha + color`, keeping its
// alpha. The second adds `color × (1 - backdrop alpha)` (see `EffectPipelines`).
@fragment
fn fs_blur_composite_multiply(input: BlurCompositeVarying) -> @location(0) vec4<f32> {
    let color = blur_composite_color(input);
    return vec4<f32>(color.rgb + (1.0 - color.a), 1.0);
}

// The layer's premultiplied color at this fragment, after its filter, coverage and opacity.
fn blur_composite_color(input: BlurCompositeVarying) -> vec4<f32> {
    if (is_clipped(input.clip_distances)) {
        return vec4<f32>(0.0);
    }
    let composite = b_blur_composites[input.composite_id];
    var bounds = scale_bounds(composite.bounds, input.scale);
    var corner_radii = corners_to_vec4(composite.corner_radii) * radius_scale(input.scale);
    var position = input.local_position;
    if (is_projective(composite.transformation)) {
        let scale = projective_scale(projection_matrix(composite.transformation),
            projection_row(composite.transformation), device_xy(input.position), position,
            rounded_rect_normal(position, bounds, corner_radii));
        position *= scale;
        bounds *= scale;
        corner_radii *= scale;
    }
    let distance = quad_sdf(position, Bounds(bounds.xy, bounds.zw),
        vec4_to_corners(corner_radii));
    let coverage = saturate(0.5 - distance) * composite.opacity;

    // Bilinear, within the centers of the image's outermost texels.
    let texel = (device_xy(input.position) - composite.region_origin) / composite.level_scale;
    let clamped = clamp(texel, vec2<f32>(0.5), composite.region_size - 0.5);
    let texture_size = vec2<f32>(textureDimensions(t_sprite, 0));
    let color = textureSampleLevel(t_sprite, s_sprite, (composite.atlas_origin + clamped) / texture_size, 0.0);
    // Brightness, contrast, grayscale, then saturate, each clamped like CSS clamps a straight
    // color to 0..1: on this premultiplied one, to 0..alpha, with contrast's offset weighted by
    // alpha. Each step is written so its default amount returns the color exactly.
    let amounts = composite.color_filter;
    let alpha = vec3<f32>(color.a);
    var rgb = clamp(color.rgb * amounts.x, vec3<f32>(0.0), alpha);
    rgb = clamp(rgb * amounts.y + alpha * (0.5 - 0.5 * amounts.y), vec3<f32>(0.0), alpha);
    rgb = filter_saturation(rgb, 1.0 - amounts.z, alpha);
    rgb = filter_saturation(rgb, amounts.w, alpha);
    return vec4<f32>(rgb, color.a) * coverage;
}

// CSS `saturate()`, with the Rec. 709 luma weights its spec rounds, clamped to 0..alpha.
fn filter_saturation(rgb: vec3<f32>, amount: f32, alpha: vec3<f32>) -> vec3<f32> {
    let luma = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    return clamp(rgb * amount + luma * (1.0 - amount), vec3<f32>(0.0), alpha);
}
