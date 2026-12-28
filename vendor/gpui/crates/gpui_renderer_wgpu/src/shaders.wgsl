/* Functions useful for debugging:

// A heat map color for debugging (blue -> cyan -> green -> yellow -> red).
fn heat_map_color(value: f32, minValue: f32, maxValue: f32, position: vec2<f32>) -> vec4<f32> {
    // Normalize value to 0-1 range
    let t = clamp((value - minValue) / (maxValue - minValue), 0.0, 1.0);

    // Heat map color calculation
    let r = t * t;
    let g = 4.0 * t * (1.0 - t);
    let b = (1.0 - t) * (1.0 - t);
    let heat_color = vec3<f32>(r, g, b);

    // Create a checkerboard pattern (black and white)
    let sum = floor(position.x / 3) + floor(position.y / 3);
    let is_odd = fract(sum * 0.5); // 0.0 for even, 0.5 for odd
    let checker_value = is_odd * 2.0; // 0.0 for even, 1.0 for odd
    let checker_color = vec3<f32>(checker_value);

    // Determine if value is in range (1.0 if in range, 0.0 if out of range)
    let in_range = step(minValue, value) * step(value, maxValue);

    // Mix checkerboard and heat map based on whether value is in range
    let final_color = mix(checker_color, heat_color, in_range);

    return vec4<f32>(final_color, 1.0);
}

*/

// Contrast and gamma correction adapted from https://github.com/microsoft/terminal/blob/1283c0f5b99a2961673249fa77c6b986efb5086c/src/renderer/atlas/dwrite.hlsl
// Copyright (c) Microsoft Corporation.
// Licensed under the MIT license.
fn color_brightness(color: vec3<f32>) -> f32 {
    // REC. 601 luminance coefficients for perceived brightness
    return dot(color, vec3<f32>(0.30, 0.59, 0.11));
}

fn light_on_dark_contrast(enhancedContrast: f32, color: vec3<f32>) -> f32 {
    let brightness = color_brightness(color);
    let multiplier = saturate(4.0 * (0.75 - brightness));
    return enhancedContrast * multiplier;
}

fn enhance_contrast(alpha: f32, k: f32) -> f32 {
    return alpha * (k + 1.0) / (alpha * k + 1.0);
}

fn enhance_contrast3(alpha: vec3<f32>, k: f32) -> vec3<f32> {
    return alpha * (k + 1.0) / (alpha * k + 1.0);
}

fn apply_alpha_correction(a: f32, b: f32, g: vec4<f32>) -> f32 {
    let brightness_adjustment = g.x * b + g.y;
    let correction = brightness_adjustment * a + (g.z * b + g.w);
    return a + a * (1.0 - a) * correction;
}

fn apply_alpha_correction3(a: vec3<f32>, b: vec3<f32>, g: vec4<f32>) -> vec3<f32> {
    let brightness_adjustment = g.x * b + g.y;
    let correction = brightness_adjustment * a + (g.z * b + g.w);
    return a + a * (1.0 - a) * correction;
}

fn apply_contrast_and_gamma_correction(sample: f32, color: vec3<f32>, enhanced_contrast_factor: f32, gamma_ratios: vec4<f32>) -> f32 {
    let enhanced_contrast = light_on_dark_contrast(enhanced_contrast_factor, color);
    let brightness = color_brightness(color);

    let contrasted = enhance_contrast(sample, enhanced_contrast);
    return apply_alpha_correction(contrasted, brightness, gamma_ratios);
}

fn apply_contrast_and_gamma_correction3(sample: vec3<f32>, color: vec3<f32>, enhanced_contrast_factor: f32, gamma_ratios: vec4<f32>) -> vec3<f32> {
    let enhanced_contrast = light_on_dark_contrast(enhanced_contrast_factor, color);

    let contrasted = enhance_contrast3(sample, enhanced_contrast);
    return apply_alpha_correction3(contrasted, color, gamma_ratios);
}

struct GlobalParams {
    viewport_size: vec2<f32>,
    path_paint_base: u32,
    path_curve_base: u32,
    depth_scale: f32,
    quad_count: u32,
    premultiplied_alpha: u32,
    // The first row of this scene's gradients in the ramp texture, and how many rows it has.
    ramp_base: u32,
    ramp_rows: u32,
    pad: u32,
    // The device pixel at the target's top left: a layer is drawn elsewhere in its texture.
    origin: vec2<f32>,
}

struct GammaParams {
    gamma_ratios: vec4<f32>,
    grayscale_enhanced_contrast: f32,
    subpixel_enhanced_contrast: f32,
    is_bgr: u32,
    pad: u32,
}

@group(0) @binding(0) var<uniform> globals: GlobalParams;
@group(0) @binding(1) var<uniform> gamma_params: GammaParams;
@group(2) @binding(0) var t_sprite: texture_2d<f32>;
@group(2) @binding(1) var s_sprite: sampler;

const M_PI_F: f32 = 3.1415926;
const GRAYSCALE_FACTORS: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

const SIMPLE_PRIMITIVE_FLAG: u32 = 0x80000000u;
// Set on the ids of quads, shadows, underlines and images whose fragments are shaded in local
// space, from `local_position`, because they are transformed.
const TRANSFORMED_PRIMITIVE_FLAG: u32 = 0x40000000u;
// Also set on those transformed with perspective, whose local space is scaled per fragment
// (see `projective_scale`).
const PROJECTIVE_PRIMITIVE_FLAG: u32 = 0x20000000u;
// Untransformed quad with no rounded corners or borders, but a non-solid background (gradient
// or pattern): skips clip, projective and SDF math in `fs_quad`.
const UNSHAPED_PRIMITIVE_FLAG: u32 = 0x10000000u;

struct Bounds {
    origin: vec2<f32>,
    size: vec2<f32>,
}

struct Corners {
    top_left: f32,
    top_right: f32,
    bottom_right: f32,
    bottom_left: f32,
}

fn corners_to_vec4(corners: Corners) -> vec4<f32> {
    return vec4<f32>(corners.top_left, corners.top_right, corners.bottom_right,
        corners.bottom_left);
}

fn vec4_to_corners(corners: vec4<f32>) -> Corners {
    return Corners(corners.x, corners.y, corners.z, corners.w);
}

struct Edges {
    top: f32,
    right: f32,
    bottom: f32,
    left: f32,
}

struct Hsla {
    h: f32,
    s: f32,
    l: f32,
    a: f32,
}

struct LinearColorStop {
    color: Hsla,
    percentage: f32,
}

struct Background {
    // 0u is Solid
    // 1u is LinearGradient
    // 2u is PatternSlash
    // 3u is Checkerboard
    // 4u is MultiStopLinearGradient
    // 5u is RadialGradient
    tag: u32,
    // 0u is sRGB color
    // 1u is Oklab color
    color_space: u32,
    solid: Hsla,
    gradient_angle_or_pattern_height: f32,
    // Stops past the last one repeat it. A two-stop linear gradient uses the first two.
    colors: array<LinearColorStop, 4>,
    // A radial gradient's center and radii, as fractions of the bounds' size.
    radial: array<f32, 4>,
    // A quad's gradient's row among its scene's ramps (see `vs_ramp`).
    ramp: u32,
}

struct AtlasTextureId {
    index: u32,
    kind: u32,
}

struct AtlasBounds {
    origin: vec2<i32>,
    size: vec2<i32>,
}

struct AtlasTile {
    texture_id: AtlasTextureId,
    tile_id: u32,
    padding: u32,
    bounds: AtlasBounds,
}

// A 3x3 matrix: `rotation_scale` and `translation` are its top rows, `perspective` and `w`
// its bottom row, which is (0, 0, 1) unless it projects. See `projective_vertex`.
struct TransformationMatrix {
    rotation_scale: mat2x2<f32>,
    translation: vec2<f32>,
    perspective: vec2<f32>,
    w: f32,
    pad: f32,
}

// The device pixel a fragment is for, from its `position`.
fn device_xy(position: vec4<f32>) -> vec2<f32> {
    return position.xy + globals.origin;
}

fn to_device_position_impl(position: vec2<f32>) -> vec4<f32> {
    let device_position = (position - globals.origin) / globals.viewport_size * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    return vec4<f32>(device_position, 0.0, 1.0);
}

fn to_device_position(unit_vertex: vec2<f32>, bounds: Bounds) -> vec4<f32> {
    let position = unit_vertex * vec2<f32>(bounds.size) + bounds.origin;
    return to_device_position_impl(position);
}

fn to_tile_position(unit_vertex: vec2<f32>, tile: AtlasTile) -> vec2<f32> {
  let atlas_size = vec2<f32>(textureDimensions(t_sprite, 0));
  return (vec2<f32>(tile.bounds.origin) + unit_vertex * vec2<f32>(tile.bounds.size)) / atlas_size;
}

fn distance_from_clip_rect_impl(position: vec2<f32>, clip_bounds: Bounds) -> vec4<f32> {
    let tl = position - clip_bounds.origin;
    let br = clip_bounds.origin + clip_bounds.size - position;
    return vec4<f32>(tl.x, br.x, tl.y, br.y);
}

fn is_projective(transform: TransformationMatrix) -> bool {
    return any(transform.perspective != vec2<f32>(0.0)) || transform.w != 1.0;
}

fn is_transformed(transform: TransformationMatrix) -> bool {
    return any(transform.rotation_scale[0] != vec2<f32>(1.0, 0.0))
        || any(transform.rotation_scale[1] != vec2<f32>(0.0, 1.0))
        || any(transform.translation != vec2<f32>(0.0))
        || is_projective(transform);
}

// A vertex of a transformed primitive. Fragments are shaded in its local space, with each
// axis scaled by how much the transformation stretches it, so that local distances are device
// pixels and antialiasing stays one pixel wide. That is exact for any rotation and scale,
// and close when a non-uniform scale is rotated within, which shears.
struct TransformedVertex {
    position: vec4<f32>,
    // The local position, multiplied by `scale`.
    local_position: vec2<f32>,
    // Distances to the content mask, which is in device space.
    clip_distances: vec4<f32>,
    // Device pixels per local pixel along each local axis.
    scale: vec2<f32>,
}

fn transformed_vertex(unit_vertex: vec2<f32>, bounds: Bounds, content_mask: Bounds,
    transform: TransformationMatrix) -> TransformedVertex {
    // Rust stores the matrix row-major, so its columns are the images of the local axes.
    let matrix = transpose(transform.rotation_scale);
    let scale = vec2<f32>(length(matrix[0]), length(matrix[1]));
    // Outset by a device pixel so that edges, which no longer fall on pixel boundaries, are
    // antialiased on both sides.
    let margin = 1.0 / max(scale, vec2<f32>(1e-6));
    let local = bounds.origin - margin + unit_vertex * (bounds.size + 2.0 * margin);
    let device = matrix * local + transform.translation;

    var out: TransformedVertex;
    out.position = to_device_position_impl(device);
    out.local_position = local * scale;
    out.clip_distances = distance_from_clip_rect_impl(device, content_mask);
    out.scale = scale;
    return out;
}

// The clip position of a local point under a projective transformation. It stays
// homogeneous, so that the GPU clips away what's behind the viewer (w <= 0) and interpolates
// what's passed to fragments perspective-correctly.
fn to_clip_position_projective(local: vec2<f32>, transform: TransformationMatrix) -> vec4<f32> {
    let device = transpose(transform.rotation_scale) * local + transform.translation;
    let w = dot(transform.perspective, local) + transform.w;
    let clip = (device - globals.origin * w) / globals.viewport_size * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0) * w;
    return vec4<f32>(clip, 0.0, w);
}

// The distances from a local point to the content mask's edges, in device space, times its w.
// Clipping only needs their signs, which interpolate exactly under perspective.
fn clip_distances_projective(local: vec2<f32>, content_mask: Bounds,
    transform: TransformationMatrix) -> vec4<f32> {
    let device = transpose(transform.rotation_scale) * local + transform.translation;
    let w = dot(transform.perspective, local) + transform.w;
    let top_left = device - content_mask.origin * w;
    let bottom_right = (content_mask.origin + content_mask.size) * w - device;
    return vec4<f32>(top_left.x, bottom_right.x, top_left.y, bottom_right.y);
}

// How far a device pixel reaches across each local axis's edges at `local`, which has to be in
// front of the viewer.
fn device_pixel(local: vec2<f32>, transform: TransformationMatrix) -> vec2<f32> {
    let matrix = transpose(transform.rotation_scale);
    let w = dot(transform.perspective, local) + transform.w;
    let device = (matrix * local + transform.translation) / w;
    // The images of the local axes there: the derivative of (M p + t) / w(p).
    let x_axis = (matrix[0] - device * transform.perspective.x) / w;
    let y_axis = (matrix[1] - device * transform.perspective.y) / w;
    let area = abs(x_axis.x * y_axis.y - x_axis.y * y_axis.x);
    return vec2<f32>(length(y_axis), length(x_axis)) / max(area, 1e-12);
}

// A vertex of a primitive transformed with perspective. Its local position isn't scaled
// (`scale` is one): how many device pixels a local one covers varies across it, so fragments
// scale it themselves, with `projective_scale`.
fn projective_vertex(unit_vertex: vec2<f32>, bounds: Bounds, content_mask: Bounds,
    transform: TransformationMatrix) -> TransformedVertex {
    let corner = bounds.origin + unit_vertex * bounds.size;
    // Outset by a device pixel across each edge, as measured at this corner, so that edges are
    // antialiased on both sides. A corner behind the viewer is clipped anyway.
    var margin = vec2<f32>(0.0);
    if (dot(transform.perspective, corner) + transform.w > 0.0) {
        margin = min(device_pixel(corner, transform), bounds.size + 1.0);
    }
    let local = corner + (unit_vertex * 2.0 - 1.0) * margin;

    var out: TransformedVertex;
    out.position = to_clip_position_projective(local, transform);
    out.local_position = local;
    out.clip_distances = clip_distances_projective(local, content_mask, transform);
    out.scale = vec2<f32>(1.0);
    return out;
}

// What fragments of a projective primitive need of its transformation: the top left 2x2, row
// by row, and the bottom row.
fn projection_matrix(transform: TransformationMatrix) -> vec4<f32> {
    return vec4<f32>(transform.rotation_scale[0], transform.rotation_scale[1]);
}

fn projection_row(transform: TransformationMatrix) -> vec3<f32> {
    return vec3<f32>(transform.perspective, transform.w);
}

// How many device pixels a local pixel covers across an edge whose local normal is `normal`,
// at a fragment of a projective primitive: `device` and `local` are where it is. Scaling its
// local space by this makes local distances to that edge device pixels, so antialiasing
// stays a pixel wide, and keeps its shape (corners stay round).
fn projective_scale(matrix: vec4<f32>, row: vec3<f32>, device: vec2<f32>, local: vec2<f32>,
    normal: vec2<f32>) -> f32 {
    let w = dot(row.xy, local) + row.z;
    // The derivative of the projection there, times w: M - device ⊗ perspective.
    let m = matrix - vec4<f32>(device.x * row.xy, device.y * row.xy);
    let determinant = m.x * m.w - m.y * m.z;
    // The gradient of the distance to the edge, in device space, times w / determinant.
    let gradient = vec2<f32>(m.w * normal.x - m.z * normal.y, m.x * normal.y - m.y * normal.x);
    return abs(determinant) / max(abs(w) * length(gradient), 1e-12);
}

// The outward normal of the nearest edge of a rounded rectangle to `point`.
fn rounded_rect_normal(point: vec2<f32>, bounds: vec4<f32>, corner_radii: vec4<f32>) -> vec2<f32> {
    let half_size = bounds.zw / 2.0;
    let center_to_point = point - bounds.xy - half_size;
    let corner_radius = pick_corner_radius(center_to_point, vec4_to_corners(corner_radii));
    let corner_to_point = abs(center_to_point) - half_size;
    let corner_center_to_point = corner_to_point + corner_radius;
    var normal = select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0),
        corner_to_point.x > corner_to_point.y);
    if (corner_radius > 0.0 && all(corner_center_to_point > vec2<f32>(0.0))) {
        normal = normalize(corner_center_to_point);
    }
    return normal * select(vec2<f32>(-1.0), vec2<f32>(1.0), center_to_point >= vec2<f32>(0.0));
}

fn scale_bounds(bounds: Bounds, scale: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(bounds.origin * scale, bounds.size * scale);
}

// Corners stay circular, so a non-uniform scale rounds them with the shorter radius.
fn radius_scale(scale: vec2<f32>) -> f32 {
    return min(scale.x, scale.y);
}

// Where a fragment of a primitive is shaded: in device space, or in local space if the
// primitive is transformed.
fn shading_position(id: u32, device_position: vec2<f32>, local_position: vec2<f32>) -> vec2<f32> {
    return select(device_position, local_position, (id & TRANSFORMED_PRIMITIVE_FLAG) != 0u);
}

fn is_clipped(clip_distances: vec4<f32>) -> bool {
    return any(clip_distances < vec4<f32>(0.0));
}

struct ClippedVertex {
    position: vec2<f32>,
    // The corner as a fraction of the original bounds.
    unit_vertex: vec2<f32>,
}

fn clip_to_mask(unit_vertex: vec2<f32>, bounds: Bounds, mask: Bounds) -> ClippedVertex {
    let origin = max(bounds.origin, mask.origin);
    let corner = min(bounds.origin + bounds.size, mask.origin + mask.size);
    let size = max(corner - origin, vec2<f32>(0.0));

    var result: ClippedVertex;
    result.position = origin + unit_vertex * size;
    result.unit_vertex = (result.position - bounds.origin) / bounds.size;
    return result;
}

// https://gamedev.stackexchange.com/questions/92015/optimized-linear-to-srgb-glsl
fn srgb_to_linear(srgb: vec3<f32>) -> vec3<f32> {
    let cutoff = srgb < vec3<f32>(0.04045);
    let higher = pow((srgb + vec3<f32>(0.055)) / vec3<f32>(1.055), vec3<f32>(2.4));
    let lower = srgb / vec3<f32>(12.92);
    return select(higher, lower, cutoff);
}

fn srgb_to_linear_component(a: f32) -> f32 {
    let cutoff = a < 0.04045;
    let higher = pow((a + 0.055) / 1.055, 2.4);
    let lower = a / 12.92;
    return select(higher, lower, cutoff);
}

fn linear_to_srgb(linear: vec3<f32>) -> vec3<f32> {
    let cutoff = linear < vec3<f32>(0.0031308);
    let higher = vec3<f32>(1.055) * pow(linear, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    let lower = linear * vec3<f32>(12.92);
    return select(higher, lower, cutoff);
}

/// Convert a linear color to sRGBA space.
fn linear_to_srgba(color: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(linear_to_srgb(color.rgb), color.a);
}

/// Convert a sRGBA color to linear space.
fn srgba_to_linear(color: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(srgb_to_linear(color.rgb), color.a);
}

/// Hsla to sRGBA conversion.
fn hsla_to_rgba(hsla: Hsla) -> vec4<f32> {
    let h = hsla.h * 6.0; // Now, it's an angle but scaled in [0, 6) range
    let s = hsla.s;
    let l = hsla.l;
    let a = hsla.a;

    let c = (1.0 - abs(2.0 * l - 1.0)) * s;
    let x = c * (1.0 - abs(h % 2.0 - 1.0));
    let m = l - c / 2.0;
    var color = vec3<f32>(m);

    if (h >= 0.0 && h < 1.0) {
        color.r += c;
        color.g += x;
    } else if (h >= 1.0 && h < 2.0) {
        color.r += x;
        color.g += c;
    } else if (h >= 2.0 && h < 3.0) {
        color.g += c;
        color.b += x;
    } else if (h >= 3.0 && h < 4.0) {
        color.g += x;
        color.b += c;
    } else if (h >= 4.0 && h < 5.0) {
        color.r += x;
        color.b += c;
    } else {
        color.r += c;
        color.b += x;
    }

    return vec4<f32>(color, a);
}

/// Convert a linear sRGB to Oklab space.
/// Reference: https://bottosson.github.io/posts/oklab/#converting-from-linear-srgb-to-oklab
fn linear_srgb_to_oklab(color: vec4<f32>) -> vec4<f32> {
	let l = 0.4122214708 * color.r + 0.5363325363 * color.g + 0.0514459929 * color.b;
	let m = 0.2119034982 * color.r + 0.6806995451 * color.g + 0.1073969566 * color.b;
	let s = 0.0883024619 * color.r + 0.2817188376 * color.g + 0.6299787005 * color.b;

	let l_ = pow(l, 1.0 / 3.0);
	let m_ = pow(m, 1.0 / 3.0);
	let s_ = pow(s, 1.0 / 3.0);

	return vec4<f32>(
		0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_,
		1.9779984951 * l_ - 2.4285922050 * m_ + 0.4505937099 * s_,
		0.0259040371 * l_ + 0.7827717662 * m_ - 0.8086757660 * s_,
		color.a
	);
}

/// Convert an Oklab color to linear sRGB space.
fn oklab_to_linear_srgb(color: vec4<f32>) -> vec4<f32> {
	let l_ = color.r + 0.3963377774 * color.g + 0.2158037573 * color.b;
	let m_ = color.r - 0.1055613458 * color.g - 0.0638541728 * color.b;
	let s_ = color.r - 0.0894841775 * color.g - 1.2914855480 * color.b;

	let l = l_ * l_ * l_;
	let m = m_ * m_ * m_;
	let s = s_ * s_ * s_;

	return vec4<f32>(
		4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
		-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
		-0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
		color.a
	);
}

fn over(below: vec4<f32>, above: vec4<f32>) -> vec4<f32> {
    let alpha = above.a + below.a * (1.0 - above.a);
    let premultiplied = above.rgb * above.a + below.rgb * below.a * (1.0 - above.a);
    return vec4<f32>(premultiplied / select(alpha, 1.0, alpha == 0.0), alpha);
}

// Selects corner radius based on quadrant.
fn pick_corner_radius(center_to_point: vec2<f32>, radii: Corners) -> f32 {
    if (center_to_point.x < 0.0) {
        if (center_to_point.y < 0.0) {
            return radii.top_left;
        } else {
            return radii.bottom_left;
        }
    } else {
        if (center_to_point.y < 0.0) {
            return radii.top_right;
        } else {
            return radii.bottom_right;
        }
    }
}

// Signed distance of the point to the quad's border - positive outside the
// border, and negative inside.
//
// See comments on similar code using `quad_sdf_impl` in `fs_quad` for
// explanation.
fn quad_sdf(point: vec2<f32>, bounds: Bounds, corner_radii: Corners) -> f32 {
    let half_size = bounds.size / 2.0;
    let center = bounds.origin + half_size;
    let center_to_point = point - center;
    let corner_radius = pick_corner_radius(center_to_point, corner_radii);
    let corner_to_point = abs(center_to_point) - half_size;
    let corner_center_to_point = corner_to_point + corner_radius;
    return quad_sdf_impl(corner_center_to_point, corner_radius);
}

fn quad_sdf_impl(corner_center_to_point: vec2<f32>, corner_radius: f32) -> f32 {
    if (corner_radius == 0.0) {
        // Fast path for unrounded corners.
        return max(corner_center_to_point.x, corner_center_to_point.y);
    } else {
        // Signed distance of the point from a quad that is inset by corner_radius.
        // It is negative inside this quad, and positive outside.
        let signed_distance_to_inset_quad =
            // 0 inside the inset quad, and positive outside.
            length(max(vec2<f32>(0.0), corner_center_to_point)) +
            // 0 outside the inset quad, and negative inside.
            min(0.0, max(corner_center_to_point.x, corner_center_to_point.y));

        return signed_distance_to_inset_quad - corner_radius;
    }
}

// Abstract away the final color transformation based on the
// target alpha compositing mode.
fn blend_color(color: vec4<f32>, alpha_factor: f32) -> vec4<f32> {
    let alpha = color.a * alpha_factor;
    let multiplier = select(1.0, alpha, globals.premultiplied_alpha != 0u);
    return vec4<f32>(color.rgb * multiplier, alpha);
}


struct PreparedBackground {
    color0: vec4<f32>,
    color1: vec4<f32>,
    tag: u32,
}

fn prepare_background(background: Background) -> PreparedBackground {
    var result: PreparedBackground;
    result.tag = background.tag;
    result.color1 = vec4<f32>(0.0);

    if (background.tag == 1u) {
        // `hsla_to_rgba` returns sRGB, which `ColorSpace::Srgb` mixes as it is.
        // Converting the endpoints to Oklab once avoids converting at every
        // stop evaluation.
        result.color0 = hsla_to_rgba(background.colors[0].color);
        result.color1 = hsla_to_rgba(background.colors[1].color);
        if (background.color_space == 1u) {
            result.color0 = linear_srgb_to_oklab(srgba_to_linear(result.color0));
            result.color1 = linear_srgb_to_oklab(srgba_to_linear(result.color1));
        }
    } else {
        result.color0 = hsla_to_rgba(background.solid);
    }

    return result;
}

// Ordered (Bayer 4x4) dither threshold, remapped to [-1, +1].
fn dither_offset(position: vec2<f32>) -> f32 {
    let cell = vec2<u32>(position) & vec2<u32>(3u);
    let z = cell.x ^ cell.y;
    let threshold = ((z & 1u) << 3u)
        | ((cell.y & 1u) << 2u)
        | (z & 2u)
        | ((cell.y & 2u) >> 1u);
    return (f32(threshold) + 0.5) * (1.0 / 8.0) - 1.0;
}

// Precomputes `(gradient.xy, gradient.z)` for a linear gradient so `t = saturate(dot(position - center, gradient.xy) + gradient.z)`.
fn linear_gradient_params(angle_deg: f32, stop0: f32, stop1: f32, bounds_size: vec2<f32>) -> vec3<f32> {
    // -90 degrees to match the CSS gradient angle.
    let radians = (angle_deg % 360.0 - 90.0) * M_PI_F / 180.0;
    var direction = vec2<f32>(cos(radians), sin(radians));

    // Expand the short side to be the same as the long side
    if (bounds_size.x > bounds_size.y) {
        direction.y *= bounds_size.y / bounds_size.x;
    } else {
        direction.x *= bounds_size.x / bounds_size.y;
    }

    let extent = select(bounds_size.y, bounds_size.x, abs(direction.x) > abs(direction.y));
    let direction_length = length(direction);
    let span = stop1 - stop0;
    // The half-extent term is exactly half of `extent`, so the
    // position-independent part reduces to this.
    let offset = 0.5 - stop0;

    if (direction_length != 0.0 && extent != 0.0) {
        if (span == 0.0) {
            const STEP: f32 = 1e6;
            return vec3<f32>(direction / (direction_length * extent) * STEP, offset * STEP);
        } else {
            return vec3<f32>(direction / (direction_length * extent * span), offset / span);
        }
    }
    return vec3<f32>(0.0);
}

fn eval_linear_gradient(
    prepared: PreparedBackground,
    color_space: u32,
    gradient: vec3<f32>,
    bounds: Bounds,
    position: vec2<f32>,
) -> vec4<f32> {
    let center = bounds.origin + bounds.size * 0.5;
    let t = saturate(dot(position - center, gradient.xy) + gradient.z);
    return dithered(two_stops_color(prepared, color_space, t), position);
}

// The color `t` of the way from a two-stop gradient's first stop to its second.
fn two_stops_color(prepared: PreparedBackground, color_space: u32, t: f32) -> vec4<f32> {
    let color = mix(prepared.color0, prepared.color1, t);
    if (color_space == 1u) {
        return linear_to_srgba(oklab_to_linear_srgb(color));
    }
    return color;
}

// Dithers to reduce banding in gradients (especially dark/alpha).
fn dithered(color: vec4<f32>, position: vec2<f32>) -> vec4<f32> {
    let dither = dither_offset(position);
    return vec4<f32>(color.rgb + dither * 1.0 / 255.0, color.a + dither * 1.5 / 255.0);
}

// A stop's color, premultiplied in the interpolation space, as CSS interpolates.
fn gradient_stop_color(stop: LinearColorStop, color_space: u32) -> vec4<f32> {
    var color = hsla_to_rgba(stop.color);
    if (color_space == 1u) {
        color = linear_srgb_to_oklab(srgba_to_linear(color));
    }
    return vec4<f32>(color.rgb * color.a, color.a);
}

// Multi-stop linear and radial gradients of paths, evaluated per fragment from the whole
// background.
fn eval_stops_gradient(background: Background, bounds: Bounds, position: vec2<f32>) -> vec4<f32> {
    // Where the fragment is along the gradient: 0 at the first stop's 0%, 1 at 100%.
    var t: f32;
    if (background.tag == 5u) {
        let r = background.radial;
        let center = bounds.origin + bounds.size * vec2<f32>(r[0], r[1]);
        t = length((position - center) / (bounds.size * vec2<f32>(r[2], r[3])));
    } else {
        let line = linear_gradient_params(background.gradient_angle_or_pattern_height, 0.0, 1.0,
            bounds.size);
        t = dot(position - (bounds.origin + bounds.size * 0.5), line.xy) + line.z;
    }
    return dithered(stops_color(background, t), position);
}

// The color of a multi-stop or radial gradient at `t`: 0 at 0%, 1 at 100%.
fn stops_color(background: Background, t: f32) -> vec4<f32> {
    var stops = background.colors;
    let segment = gradient_segment(vec4<f32>(stops[0].percentage, stops[1].percentage,
        stops[2].percentage, stops[3].percentage), t);
    let k = segment.stop;
    let color_space = background.color_space;
    return unmix(mix(gradient_stop_color(stops[k - 1u], color_space),
        gradient_stop_color(stops[k], color_space), segment.along), color_space);
}

struct GradientSegment {
    // It's between this stop and the one before.
    stop: u32,
    along: f32,
}

// The segment of a gradient with stops `at` those positions that `t` is in; at a hard stop (equal
// positions) the later wins.
fn gradient_segment(at: vec4<f32>, t: f32) -> GradientSegment {
    var positions = array<f32, 4>(at.x, at.y, at.z, at.w);
    let k = 1u + u32(t >= at.y) + u32(t >= at.z);
    let start = positions[k - 1u];
    let end = positions[k];
    return GradientSegment(k,
        select(step(end, t), saturate((t - start) / (end - start)), end > start));
}

// The straight sRGB color of one that was mixed premultiplied in `color_space`.
fn unmix(mixed: vec4<f32>, color_space: u32) -> vec4<f32> {
    var color = mixed;
    if (color.a > 0.0) {
        color = vec4<f32>(color.rgb / color.a, color.a);
    }
    if (color_space == 1u) {
        color = linear_to_srgba(oklab_to_linear_srgb(color));
    }
    return color;
}

fn background_color_with_params(
    prepared: PreparedBackground,
    color_space: u32,
    params: vec3<f32>,
    bounds: Bounds,
    position: vec2<f32>,
) -> vec4<f32> {
    var color = prepared.color0;
    if (prepared.tag == 0u) {
        return color;
    }

    switch (prepared.tag) {
        case 1u: {
            color = eval_linear_gradient(prepared, color_space, params, bounds, position);
        }
        case 2u: {
            // pattern slash
            let pattern_height_encoded = params.x;
            let pattern_width = (pattern_height_encoded / 65535.0) / 255.0;
            let pattern_interval = (pattern_height_encoded % 65535.0) / 255.0;
            let pattern_height = pattern_width + pattern_interval;
            let stripe_angle = M_PI_F / 4.0;
            let stripe_direction = vec2<f32>(cos(stripe_angle), sin(stripe_angle));
            let pattern_period = pattern_height * sin(stripe_angle);
            let threshold = pattern_period * (pattern_width / pattern_height) / 2.0;
            let pattern = dot(position - bounds.origin, stripe_direction) % pattern_period;
            let distance = min(pattern, pattern_period - pattern) - threshold;
            color.a *= saturate(0.5 - distance);
        }
        case 3u: {
            // checkerboard
            let cell_size = params.x;
            let relative_position = position - bounds.origin;
            let x_index = floor(relative_position.x / cell_size);
            let y_index = floor(relative_position.y / cell_size);
            color.a *= saturate((x_index + y_index) % 2.0);
        }
        default: {}
    }

    return color;
}

fn background_color(prepared: PreparedBackground, background: Background, bounds: Bounds,
    position: vec2<f32>) -> vec4<f32> {
    if (background.tag >= 4u) {
        return eval_stops_gradient(background, bounds, position);
    }
    var params = vec3<f32>(background.gradient_angle_or_pattern_height, 0.0, 0.0);
    if (prepared.tag == 1u) {
        params = linear_gradient_params(
            background.gradient_angle_or_pattern_height,
            background.colors[0].percentage,
            background.colors[1].percentage,
            bounds.size,
        );
    }
    return background_color_with_params(prepared, background.color_space, params, bounds, position);
}

// --- quads --- //

struct Quad {
    order: u32,
    border_style: u32,
    bounds: Bounds,
    content_mask: Bounds,
    background: Background,
    border_color: Hsla,
    corner_radii: Corners,
    border_widths: Edges,
    transformation: TransformationMatrix,
}

fn has_rounded_corners(corner_radii: Corners) -> bool {
    return corner_radii.top_left != 0.0
        || corner_radii.top_right != 0.0
        || corner_radii.bottom_right != 0.0
        || corner_radii.bottom_left != 0.0;
}

fn has_border(border_widths: Edges) -> bool {
    return border_widths.top != 0.0
        || border_widths.right != 0.0
        || border_widths.bottom != 0.0
        || border_widths.left != 0.0;
}

fn is_shaped(quad: Quad) -> bool {
    return has_rounded_corners(quad.corner_radii) || has_border(quad.border_widths);
}

const CULLED_POSITION: vec4<f32> = vec4<f32>(0.0, 0.0, 0.0, 1.0);

fn quad_depth(quad_id: u32) -> f32 {
    return saturate(f32(quad_id + 1u) * globals.depth_scale);
}

// Opaque rectangles are drawn wholly by the opaque pass instead of the quad pass.
fn is_opaque_rectangle(quad: Quad) -> bool {
    return quad.background.tag == 0u
        && quad.background.solid.a >= 1.0
        && !has_rounded_corners(quad.corner_radii)
        && !has_border(quad.border_widths)
        && !is_transformed(quad.transformation);
}

struct QuadVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) border_color: vec4<f32>,
    @location(1) @interpolate(flat) quad_id: u32,
    // A solid's or a pattern's color, or a two-stop gradient's first one, ready to mix; or another
    // gradient's row in the ramp texture and how much of it its ramp takes.
    @location(2) @interpolate(flat) background_color0: vec4<f32>,
    // A two-stop gradient's second color.
    @location(14) @interpolate(flat) background_color1: vec4<f32>,
    // Where along its colors a gradient is: x, or for a radial one the length.
    @location(3) gradient: vec2<f32>,
    @location(4) @interpolate(flat) background_tag: u32,
    // What the fragment stage needs of the instance, so that it doesn't read the
    // instance again for every pixel: where instances travel in a texture, that is a
    // dozen texel fetches a pixel, the costliest thing a frame does on a mobile GPU.
    @location(5) @interpolate(flat) bounds: vec4<f32>,
    @location(6) @interpolate(flat) corner_radii: vec4<f32>,
    @location(7) @interpolate(flat) border_widths: vec4<f32>,
    @location(8) @interpolate(flat) pattern_height: f32,
    // The background's color space and the border style.
    @location(9) @interpolate(flat) styles: vec2<u32>,
    @location(10) local_position: vec2<f32>,
    @location(11) clip_distances: vec4<f32>,
    // See `projection_matrix`; set only when transformed with perspective.
    @location(12) @interpolate(flat) projection_matrix: vec4<f32>,
    @location(13) @interpolate(flat) projection_row: vec3<f32>,
}

@vertex
fn vs_quad(@builtin(vertex_index) vertex_id: u32, @builtin(instance_index) instance_id: u32) -> QuadVarying {
    let quad = load_quad(instance_id);

    var out = QuadVarying();
    if (is_opaque_rectangle(quad)) {
        out.position = CULLED_POSITION;
        return out;
    }

    // The first four of the strip's vertices are the corners, and the rest repeat the last. But a
    // border without a background is drawn as a frame around the box that nothing is drawn in:
    // its vertices alternate between the outer and the inner corners, clockwise.
    var bounds = quad.bounds;
    var corner = min(vertex_id, 3u);
    var unit_vertex = vec2<f32>(f32(corner & 1u), 0.5 * f32(corner & 2u));
    var is_inner = false;
    if (quad.background.tag == 0u && quad.background.solid.a == 0.0) {
        // Two device pixels in, as transformed vertices are moved out by one.
        let inner = inner_box(quad, 2.5);
        if (all(inner.size > vec2<f32>(0.0))) {
            corner = (vertex_id / 2u) % 4u;
            unit_vertex = vec2<f32>(f32(corner == 1u || corner == 2u), f32(corner / 2u));
            is_inner = (vertex_id & 1u) != 0u;
            if (is_inner) {
                bounds = inner;
            }
        }
    }

    var scale = vec2<f32>(1.0);
    // Where the vertex is, in the space `out.bounds` is in.
    var position: vec2<f32>;
    if (is_projective(quad.transformation)) {
        let transformed = projective_vertex(unit_vertex, bounds, quad.content_mask,
            quad.transformation);
        out.position = transformed.position;
        out.local_position = transformed.local_position;
        position = transformed.local_position;
        out.clip_distances = transformed.clip_distances;
        out.quad_id = instance_id | TRANSFORMED_PRIMITIVE_FLAG | PROJECTIVE_PRIMITIVE_FLAG;
        out.projection_matrix = projection_matrix(quad.transformation);
        out.projection_row = projection_row(quad.transformation);
    } else if (is_transformed(quad.transformation)) {
        let transformed = transformed_vertex(unit_vertex, bounds, quad.content_mask,
            quad.transformation);
        out.position = transformed.position;
        out.local_position = transformed.local_position;
        position = transformed.local_position;
        out.clip_distances = transformed.clip_distances;
        out.quad_id = instance_id | TRANSFORMED_PRIMITIVE_FLAG;
        scale = transformed.scale;
    } else {
        position = clip_to_mask(unit_vertex, bounds, quad.content_mask).position;
        if (is_inner) {
            let mask = quad.content_mask;
            position = clamp(bounds.origin + unit_vertex * bounds.size, mask.origin,
                mask.origin + mask.size);
        }
        out.position = to_device_position_impl(position);
        out.clip_distances = vec4<f32>(1.0);
        if (!is_shaped(quad)) {
            out.quad_id = instance_id | select(UNSHAPED_PRIMITIVE_FLAG, SIMPLE_PRIMITIVE_FLAG, quad.background.tag == 0u);
        } else {
            out.quad_id = instance_id;
        }
    }
    // Clip positions are homogeneous under perspective; otherwise w is one.
    out.position.z = quad_depth(instance_id) * out.position.w;

    out.border_color = hsla_to_rgba(quad.border_color);
    out.bounds = scale_bounds(quad.bounds, scale);
    out.corner_radii = corners_to_vec4(quad.corner_radii) * radius_scale(scale);
    out.border_widths = vec4<f32>(quad.border_widths.top, quad.border_widths.right,
        quad.border_widths.bottom, quad.border_widths.left) * scale.yxyx;
    out.background_tag = quad.background.tag;
    out.pattern_height = quad.background.gradient_angle_or_pattern_height;
    out.styles = vec2<u32>(quad.background.color_space, quad.border_style);
    if (has_ramp(quad.background)) {
        out.background_color0.x = f32(globals.ramp_base + quad.background.ramp);
        out.background_color0.y = ramp_width(quad.bounds);
    } else {
        let background = prepare_background(quad.background);
        out.background_color0 = background.color0;
        out.background_color1 = background.color1;
    }
    if (has_ramp(quad.background) || quad.background.tag == 1u) {
        out.gradient = gradient_position(quad.background, Bounds(out.bounds.xy, out.bounds.zw),
            position);
    }
    return out;
}

// The box in a quad's bounds that its border and round corners don't reach, `margin` device
// pixels further in. It has no size if there's none, or part of the quad is behind the viewer.
fn inner_box(quad: Quad, margin: f32) -> Bounds {
    let bounds = quad.bounds;
    var pixel = vec2<f32>(1.0);
    if (is_transformed(quad.transformation)) {
        pixel = vec2<f32>(0.0);
        for (var i = 0u; i < 4u; i++) {
            let corner = bounds.origin + bounds.size * vec2<f32>(f32(i & 1u), f32(i >> 1u));
            if (dot(quad.transformation.perspective, corner) + quad.transformation.w <= 1e-3) {
                return Bounds(bounds.origin, vec2<f32>(0.0));
            }
            pixel = max(pixel, device_pixel(corner, quad.transformation));
        }
    }
    // Inside a circle's corner, a box starts 1 - 1 / sqrt(2) of the radius from either edge.
    let radii = corners_to_vec4(quad.corner_radii);
    let round = 0.293 * max(max(radii.x, radii.y), max(radii.z, radii.w));
    let border = quad.border_widths;
    let start = vec2<f32>(border.left, border.top) + round + margin * pixel;
    let end = vec2<f32>(border.right, border.bottom) + round + margin * pixel;
    return Bounds(bounds.origin + start, bounds.size - start - end);
}

// The quad's background color at `position`.
fn quad_background(input: QuadVarying, bounds: Bounds, position: vec2<f32>) -> vec4<f32> {
    let prepared = PreparedBackground(input.background_color0, input.background_color1,
        input.background_tag);
    if (input.background_tag == 1u) {
        let color = two_stops_color(prepared, input.styles.x, saturate(input.gradient.x));
        return dithered(color, position);
    }
    if (input.background_tag >= 4u) {
        let t = select(input.gradient.x, length(input.gradient), input.background_tag == 5u);
        // The sliver more keeps what's right at a hard stop on its far side.
        let width = input.background_color0.y;
        let column = i32(min(saturate(t) * width + 0.02, width - 1.0));
        let color = textureLoad(t_sprite, vec2<i32>(column, i32(input.background_color0.x)), 0);
        return dithered(color, position);
    }
    return background_color_with_params(prepared, 0u, vec3<f32>(input.pattern_height), bounds,
        position);
}

@fragment
fn fs_quad(input: QuadVarying) -> @location(0) vec4<f32> {
    if ((input.quad_id & SIMPLE_PRIMITIVE_FLAG) != 0u) {
        return blend_color(input.background_color0, 1.0);
    }
    if ((input.quad_id & UNSHAPED_PRIMITIVE_FLAG) != 0u) {
        let background = quad_background(input, Bounds(input.bounds.xy, input.bounds.zw),
            device_xy(input.position));
        return blend_color(background, 1.0);
    }
    if (is_clipped(input.clip_distances)) {
        return vec4<f32>(0.0);
    }
    var position = shading_position(input.quad_id, device_xy(input.position), input.local_position);
    var bounds = input.bounds;
    var corner_radii = input.corner_radii;
    var border_widths = input.border_widths;
    if ((input.quad_id & PROJECTIVE_PRIMITIVE_FLAG) != 0u) {
        let scale = projective_scale(input.projection_matrix, input.projection_row,
            device_xy(input.position), position, rounded_rect_normal(position, bounds, corner_radii));
        position *= scale;
        bounds *= scale;
        corner_radii *= scale;
        border_widths *= scale;
    }

    var quad: Quad;
    quad.bounds = Bounds(bounds.xy, bounds.zw);
    quad.corner_radii = vec4_to_corners(corner_radii);
    quad.border_widths = Edges(border_widths.x, border_widths.y, border_widths.z,
        border_widths.w);
    quad.border_style = input.styles.y;
    let background = quad_background(input, quad.bounds, position);
    let unrounded = !has_rounded_corners(quad.corner_radii);

    let size = quad.bounds.size;
    let half_size = size / 2.0;
    let point = position - quad.bounds.origin;
    let center_to_point = point - half_size;

    // Signed distance field threshold for inclusion of pixels. 0.5 is the
    // minimum distance between the center of the pixel and the edge.
    let antialias_threshold = 0.5;

    // Radius of the nearest corner
    let corner_radius = pick_corner_radius(center_to_point, quad.corner_radii);

    // Width of the nearest borders
    let border = vec2<f32>(
        select(
            quad.border_widths.right,
            quad.border_widths.left,
            center_to_point.x < 0.0),
        select(
            quad.border_widths.bottom,
            quad.border_widths.top,
            center_to_point.y < 0.0));

    // 0-width borders are reduced so that `inner_sdf >= antialias_threshold`.
    // The purpose of this is to not draw antialiasing pixels in this case.
    let reduced_border =
        vec2<f32>(select(border.x, -antialias_threshold, border.x == 0.0),
                  select(border.y, -antialias_threshold, border.y == 0.0));

    // Vector from the corner of the quad bounds to the point, after mirroring
    // the point into the bottom right quadrant. Both components are <= 0.
    let corner_to_point = abs(center_to_point) - half_size;

    // Vector from the point to the center of the rounded corner's circle, also
    // mirrored into bottom right quadrant.
    let corner_center_to_point = corner_to_point + corner_radius;

    // Whether the nearest point on the border is rounded
    let is_near_rounded_corner =
            corner_center_to_point.x >= 0 &&
            corner_center_to_point.y >= 0;

    // Vector from straight border inner corner to point.
    let straight_border_inner_corner_to_point = corner_to_point + reduced_border;

    // Whether the point is beyond the inner edge of the straight border.
    let is_beyond_inner_straight_border =
            straight_border_inner_corner_to_point.x > 0 ||
            straight_border_inner_corner_to_point.y > 0;

    // Whether the point is far enough inside the quad, such that the pixels are
    // not affected by the straight border, or without one by the quad's own
    // edge, which is antialiased where it doesn't lie between pixels.
    let is_within_inner_straight_border =
        corner_to_point.x + border.x <= -antialias_threshold &&
        corner_to_point.y + border.y <= -antialias_threshold;

    // Fast path for points that must be part of the background.
    //
    // This could be optimized further for large rounded corners by including
    // points in an inscribed rectangle, or some other quick linear check.
    // However, that might negatively impact performance in the case of
    // reasonable sizes for rounded corners.
    if (is_within_inner_straight_border && !is_near_rounded_corner) {
        return blend_color(background, 1.0);
    }

    // Signed distance of the point to the outside edge of the quad's border. It
    // is positive outside this edge, and negative inside.
    let outer_sdf = quad_sdf_impl(corner_center_to_point, corner_radius);

    // Approximate signed distance of the point to the inside edge of the quad's
    // border. It is negative outside this edge (within the border), and
    // positive inside.
    //
    // This is not always an accurate signed distance:
    // * The rounded portions with varying border width use an approximation of
    //   nearest-point-on-ellipse.
    // * When it is quickly known to be outside the edge, -1.0 is used.
    var inner_sdf = 0.0;
    if (corner_center_to_point.x <= 0 || corner_center_to_point.y <= 0) {
        // Fast paths for straight borders.
        inner_sdf = -max(straight_border_inner_corner_to_point.x,
                         straight_border_inner_corner_to_point.y);
    } else if (is_beyond_inner_straight_border) {
        // Fast path for points that must be outside the inner edge.
        inner_sdf = -1.0;
    } else if (reduced_border.x == reduced_border.y) {
        // Fast path for circular inner edge.
        inner_sdf = -(outer_sdf + reduced_border.x);
    } else {
        let ellipse_radii = max(vec2<f32>(0.0), corner_radius - reduced_border);
        inner_sdf = quarter_ellipse_sdf(corner_center_to_point, ellipse_radii);
    }

    // Negative when inside the border
    let border_sdf = max(inner_sdf, outer_sdf);

    var color = background;
    if (border_sdf < antialias_threshold) {
        var border_color = input.border_color;

        // Dashed border logic when border_style == 1
        if (quad.border_style == 1) {
            // Position along the perimeter in "dash space", where each dash
            // period has length 1
            var t = 0.0;

            // Total number of dash periods, so that the dash spacing can be
            // adjusted to evenly divide it
            var max_t = 0.0;

            // Border width is proportional to dash size. This is the behavior
            // used by browsers, but also avoids dashes from different segments
            // overlapping when dash size is smaller than the border width.
            //
            // Dash pattern: (2 * border width) dash, (1 * border width) gap
            let dash_length_per_width = 2.0;
            let dash_gap_per_width = 1.0;
            let dash_period_per_width = dash_length_per_width + dash_gap_per_width;

            // Since the dash size is determined by border width, the density of
            // dashes varies. Multiplying a pixel distance by this returns a
            // position in dash space - it has units (dash period / pixels). So
            // a dash velocity of (1 / 10) is 1 dash every 10 pixels.
            var dash_velocity = 0.0;

            // Dividing this by the border width gives the dash velocity
            let dv_numerator = 1.0 / dash_period_per_width;

            if (unrounded) {
                // When corners aren't rounded, the dashes are separately laid
                // out on each straight line, rather than around the whole
                // perimeter. This way each line starts and ends with a dash.
                let is_horizontal =
                        corner_center_to_point.x <
                        corner_center_to_point.y;

                // When applying dashed borders to just some, not all, the sides.
                // The way we chose border widths above sometimes comes with a 0 width value.
                // So we choose again to avoid division by zero.
                // TODO: A better solution exists taking a look at the whole file.
                // this does not fix single dashed borders at the corners
                let dashed_border = vec2<f32>(
                        max(
                            quad.border_widths.bottom,
                            quad.border_widths.top,
                        ),
                        max(
                            quad.border_widths.right,
                            quad.border_widths.left,
                        )
                   );

                let border_width = select(dashed_border.y, dashed_border.x, is_horizontal);
                dash_velocity = dv_numerator / border_width;
                t = select(point.y, point.x, is_horizontal) * dash_velocity;
                max_t = select(size.y, size.x, is_horizontal) * dash_velocity;
            } else {
                // When corners are rounded, the dashes are laid out clockwise
                // around the whole perimeter.

                let r_tr = quad.corner_radii.top_right;
                let r_br = quad.corner_radii.bottom_right;
                let r_bl = quad.corner_radii.bottom_left;
                let r_tl = quad.corner_radii.top_left;

                let w_t = quad.border_widths.top;
                let w_r = quad.border_widths.right;
                let w_b = quad.border_widths.bottom;
                let w_l = quad.border_widths.left;

                // Straight side dash velocities
                let dv_t = select(dv_numerator / w_t, 0.0, w_t <= 0.0);
                let dv_r = select(dv_numerator / w_r, 0.0, w_r <= 0.0);
                let dv_b = select(dv_numerator / w_b, 0.0, w_b <= 0.0);
                let dv_l = select(dv_numerator / w_l, 0.0, w_l <= 0.0);

                // Straight side lengths in dash space
                let s_t = (size.x - r_tl - r_tr) * dv_t;
                let s_r = (size.y - r_tr - r_br) * dv_r;
                let s_b = (size.x - r_br - r_bl) * dv_b;
                let s_l = (size.y - r_bl - r_tl) * dv_l;

                let corner_dash_velocity_tr = corner_dash_velocity(dv_t, dv_r);
                let corner_dash_velocity_br = corner_dash_velocity(dv_b, dv_r);
                let corner_dash_velocity_bl = corner_dash_velocity(dv_b, dv_l);
                let corner_dash_velocity_tl = corner_dash_velocity(dv_t, dv_l);

                // Corner lengths in dash space
                let c_tr = r_tr * (M_PI_F / 2.0) * corner_dash_velocity_tr;
                let c_br = r_br * (M_PI_F / 2.0) * corner_dash_velocity_br;
                let c_bl = r_bl * (M_PI_F / 2.0) * corner_dash_velocity_bl;
                let c_tl = r_tl * (M_PI_F / 2.0) * corner_dash_velocity_tl;

                // Cumulative dash space upto each segment
                let upto_tr = s_t;
                let upto_r = upto_tr + c_tr;
                let upto_br = upto_r + s_r;
                let upto_b = upto_br + c_br;
                let upto_bl = upto_b + s_b;
                let upto_l = upto_bl + c_bl;
                let upto_tl = upto_l + s_l;
                max_t = upto_tl + c_tl;

                if (is_near_rounded_corner) {
                    let radians = atan2(corner_center_to_point.y,
                                        corner_center_to_point.x);
                    let corner_t = radians * corner_radius;

                    if (center_to_point.x >= 0.0) {
                        if (center_to_point.y < 0.0) {
                            dash_velocity = corner_dash_velocity_tr;
                            // Subtracted because radians is pi/2 to 0 when
                            // going clockwise around the top right corner,
                            // since the y axis has been flipped
                            t = upto_r - corner_t * dash_velocity;
                        } else {
                            dash_velocity = corner_dash_velocity_br;
                            // Added because radians is 0 to pi/2 when going
                            // clockwise around the bottom-right corner
                            t = upto_br + corner_t * dash_velocity;
                        }
                    } else {
                        if (center_to_point.y >= 0.0) {
                            dash_velocity = corner_dash_velocity_bl;
                            // Subtracted because radians is pi/2 to 0 when
                            // going clockwise around the bottom-left corner,
                            // since the x axis has been flipped
                            t = upto_l - corner_t * dash_velocity;
                        } else {
                            dash_velocity = corner_dash_velocity_tl;
                            // Added because radians is 0 to pi/2 when going
                            // clockwise around the top-left corner, since both
                            // axis were flipped
                            t = upto_tl + corner_t * dash_velocity;
                        }
                    }
                } else {
                    // Straight borders
                    let is_horizontal =
                            corner_center_to_point.x <
                            corner_center_to_point.y;
                    if (is_horizontal) {
                        if (center_to_point.y < 0.0) {
                            dash_velocity = dv_t;
                            t = (point.x - r_tl) * dash_velocity;
                        } else {
                            dash_velocity = dv_b;
                            t = upto_bl - (point.x - r_bl) * dash_velocity;
                        }
                    } else {
                        if (center_to_point.x < 0.0) {
                            dash_velocity = dv_l;
                            t = upto_tl - (point.y - r_tl) * dash_velocity;
                        } else {
                            dash_velocity = dv_r;
                            t = upto_r + (point.y - r_tr) * dash_velocity;
                        }
                    }
                }
            }

            let dash_length = dash_length_per_width / dash_period_per_width;
            let desired_dash_gap = dash_gap_per_width / dash_period_per_width;

            // Straight borders should start and end with a dash, so max_t is
            // reduced to cause this.
            max_t -= select(0.0, dash_length, unrounded);
            if (max_t >= 1.0) {
                // Adjust dash gap to evenly divide max_t.
                let dash_count = floor(max_t);
                let dash_period = max_t / dash_count;
                border_color.a *= dash_alpha(
                    t,
                    dash_period,
                    dash_length,
                    dash_velocity,
                    antialias_threshold);
            } else if (unrounded) {
                // When there isn't enough space for the full gap between the
                // two start / end dashes of a straight border, reduce gap to
                // make them fit.
                let dash_gap = max_t - dash_length;
                if (dash_gap > 0.0) {
                    let dash_period = dash_length + dash_gap;
                    border_color.a *= dash_alpha(
                        t,
                        dash_period,
                        dash_length,
                        dash_velocity,
                        antialias_threshold);
                }
            }
        }

        border_color.a *= saturate(antialias_threshold - inner_sdf);
        color = over(background, border_color);
    }

    return blend_color(color, saturate(antialias_threshold - outer_sdf));
}

// Returns the dash velocity of a corner given the dash velocity of the two
// sides, by returning the slower velocity (larger dashes).
//
// Since 0 is used for dash velocity when the border width is 0 (instead of
// +inf), this returns the other dash velocity in that case.
//
// An alternative to this might be to appropriately interpolate the dash
// velocity around the corner, but that seems overcomplicated.
fn corner_dash_velocity(dv1: f32, dv2: f32) -> f32 {
    if (dv1 == 0.0) {
        return dv2;
    } else if (dv2 == 0.0) {
        return dv1;
    } else {
        return min(dv1, dv2);
    }
}

// Returns alpha used to render antialiased dashes.
// `t` is within the dash when `fmod(t, period) < length`.
fn dash_alpha(t: f32, period: f32, length: f32, dash_velocity: f32, antialias_threshold: f32) -> f32 {
    let half_period = period / 2;
    let half_length = length / 2;
    // Value in [-half_period, half_period].
    // The dash is in [-half_length, half_length].
    let centered = fmod(t + half_period - half_length, period) - half_period;
    // Signed distance for the dash, negative values are inside the dash.
    let signed_distance = abs(centered) - half_length;
    // Antialiased alpha based on the signed distance.
    return saturate(antialias_threshold - signed_distance / dash_velocity);
}

// This approximates distance to the nearest point to a quarter ellipse in a way
// that is sufficient for anti-aliasing when the ellipse is not very eccentric.
// The components of `point` are expected to be positive.
//
// Negative on the outside and positive on the inside.
fn quarter_ellipse_sdf(point: vec2<f32>, radii: vec2<f32>) -> f32 {
    // Scale the space to treat the ellipse like a unit circle.
    let circle_vec = point / radii;
    let unit_circle_sdf = length(circle_vec) - 1.0;
    // Approximate up-scaling of the length by using the average of the radii.
    //
    // TODO: A better solution would be to use the gradient of the implicit
    // function for an ellipse to approximate a scaling factor.
    return unit_circle_sdf * (radii.x + radii.y) * -0.5;
}

// Modulus that has the same sign as `a`.
fn fmod(a: f32, b: f32) -> f32 {
    return a - b * trunc(a / b);
}

// --- opaque quads --- //

struct OpaqueQuadVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
}

@vertex
fn vs_opaque_quad(@builtin(vertex_index) vertex_id: u32, @builtin(instance_index) instance_id: u32) -> OpaqueQuadVarying {
    let quad_id = globals.quad_count - 1u - instance_id;
    let quad = load_quad(quad_id);

    var out = OpaqueQuadVarying();
    out.position = CULLED_POSITION;
    if (quad.background.tag != 0u || quad.background.solid.a < 1.0) {
        return out;
    }
    // Of a quad with a border, round corners or a transformation, only the box inside is drawn
    // here, which hides what's under it. The quad pass draws the rest.
    var bounds = quad.bounds;
    if (!is_opaque_rectangle(quad)) {
        bounds = inner_box(quad, 1.5);
        if (any(bounds.size <= vec2<f32>(0.0))) {
            return out;
        }
    }

    let unit_vertex = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
    if (is_transformed(quad.transformation)) {
        // Fragments aren't clipped here, so the content mask has to hold all of it.
        for (var i = 0u; i < 4u; i++) {
            let corner = bounds.origin + bounds.size * vec2<f32>(f32(i & 1u), f32(i >> 1u));
            if (is_clipped(clip_distances_projective(corner, quad.content_mask,
                quad.transformation))) {
                return out;
            }
        }
        out.position = to_clip_position_projective(bounds.origin + unit_vertex * bounds.size,
            quad.transformation);
    } else {
        let clipped = clip_to_mask(unit_vertex, bounds, quad.content_mask);
        out.position = to_device_position_impl(clipped.position);
    }
    out.position.z = quad_depth(quad_id) * out.position.w;
    out.color = blend_color(hsla_to_rgba(quad.background.solid), 1.0);
    return out;
}

@fragment
fn fs_opaque_quad(input: OpaqueQuadVarying) -> @location(0) vec4<f32> {
    return input.color;
}

// --- gradient ramps --- //

// The colors along each quad's multi-stop or radial gradient are computed once a frame, into a row
// of a texture that its fragments then look their color up in: finding the stops, mixing them in
// Oklab and coming back takes ten times as long, and such gradients often fill the frame. A
// two-stop gradient's fragments mix its colors themselves, which is about as fast as looking it
// up on a GPU, and faster without one.
const RAMP_WIDTH: f32 = 2048.0;

// A small box's ramp is shorter, or it would take longer than the box. `Scene::finish` has boxes
// share a row by the same measure.
fn ramp_width(bounds: Bounds) -> f32 {
    return select(RAMP_WIDTH, RAMP_WIDTH / 8.0, all(bounds.size <= vec2<f32>(128.0)));
}

fn has_ramp(background: Background) -> bool {
    return background.tag >= 4u;
}

// Where a ramp starts and ends in its gradient: stops can be before 0% and after 100%.
fn ramp_range(background: Background) -> vec2<f32> {
    let first = select(min(background.colors[0].percentage, 0.0), 0.0, background.tag == 5u);
    return vec2<f32>(first, max(background.colors[3].percentage, 1.0));
}

// Where along its colors a gradient is at `position`, which interpolates linearly: from its first
// stop, at 0, to its second, at 1, or through its ramp.
fn gradient_position(background: Background, bounds: Bounds, position: vec2<f32>) -> vec2<f32> {
    let range = ramp_range(background);
    if (background.tag == 5u) {
        let r = background.radial;
        let center = bounds.origin + bounds.size * vec2<f32>(r[0], r[1]);
        return (position - center) / (bounds.size * vec2<f32>(r[2], r[3]) * range.y);
    }
    let stops = select(range,
        vec2<f32>(background.colors[0].percentage, background.colors[1].percentage),
        background.tag == 1u);
    let line = linear_gradient_params(background.gradient_angle_or_pattern_height, stops.x,
        stops.y, bounds.size);
    return vec2<f32>(dot(position - (bounds.origin + bounds.size * 0.5), line.xy) + line.z, 0.0);
}

struct RampVarying {
    @builtin(position) position: vec4<f32>,
    // Where it is in the gradient: 0 at 0%, 1 at 100%.
    @location(0) t: f32,
    // The stops' positions and premultiplied colors, ready to mix.
    @location(1) @interpolate(flat) at: vec4<f32>,
    @location(2) @interpolate(flat) color0: vec4<f32>,
    @location(3) @interpolate(flat) color1: vec4<f32>,
    @location(4) @interpolate(flat) color2: vec4<f32>,
    @location(5) @interpolate(flat) color3: vec4<f32>,
    @location(6) @interpolate(flat) color_space: u32,
}

@vertex
fn vs_ramp(@builtin(vertex_index) vertex_id: u32, @builtin(instance_index) instance_id: u32) -> RampVarying {
    let quad = load_quad(instance_id);
    let background = quad.background;
    var out = RampVarying();
    out.position = CULLED_POSITION;
    if (!has_ramp(background)) {
        return out;
    }
    let range = ramp_range(background);
    let end = f32(vertex_id & 1u);
    let row = f32(globals.ramp_base + background.ramp) + 0.5 * f32(vertex_id & 2u);
    out.position = vec4<f32>(2.0 * end * ramp_width(quad.bounds) / RAMP_WIDTH - 1.0,
        1.0 - 2.0 * row / f32(globals.ramp_rows), 0.0, 1.0);
    out.t = mix(range.x, range.y, end);
    out.color_space = background.color_space;
    var stops = background.colors;
    out.at = vec4<f32>(stops[0].percentage, stops[1].percentage, stops[2].percentage,
        stops[3].percentage);
    out.color0 = gradient_stop_color(stops[0], background.color_space);
    out.color1 = gradient_stop_color(stops[1], background.color_space);
    out.color2 = gradient_stop_color(stops[2], background.color_space);
    out.color3 = gradient_stop_color(stops[3], background.color_space);
    return out;
}

@fragment
fn fs_ramp(input: RampVarying) -> @location(0) vec4<f32> {
    let segment = gradient_segment(input.at, input.t);
    var colors = array<vec4<f32>, 4>(input.color0, input.color1, input.color2, input.color3);
    return unmix(mix(colors[segment.stop - 1u], colors[segment.stop], segment.along),
        input.color_space);
}

// --- shadows --- //

struct Shadow {
    order: u32,
    blur_radius: f32,
    // The area the shadow paints: the blurred extent of a drop shadow, or the element
    // that an inset shadow is clipped to.
    bounds: Bounds,
    corner_radii: Corners,
    content_mask: Bounds,
    color: Hsla,
    // The shape that is blurred: the silhouette of a drop shadow, or the hole of an
    // inset shadow.
    shape_bounds: Bounds,
    shape_corner_radii: Corners,
    // 0 = drop shadow, 1 = inset shadow.
    inset: u32,
    pad: u32, // align to 8 bytes
    transformation: TransformationMatrix,
}

struct ShadowVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    @location(1) @interpolate(flat) shadow_id: u32,
    @location(2) @interpolate(flat) blur_shape: vec4<f32>,
    @location(3) @interpolate(flat) blur_r1: vec4<f32>,
    @location(4) @interpolate(flat) blur_exponent: vec4<f32>,
    @location(5) @interpolate(flat) blur_scale: vec4<f32>,
    // What the fragment stage needs of the instance, so that it doesn't read the
    // instance again for every pixel: where instances travel in a texture, that is a
    // dozen texel fetches a pixel, the costliest thing a frame does on a mobile GPU.
    @location(6) @interpolate(flat) bounds: vec4<f32>,
    @location(7) @interpolate(flat) corner_radii: vec4<f32>,
    @location(8) @interpolate(flat) shape_bounds: vec4<f32>,
    @location(9) @interpolate(flat) shape_corner_radii: vec4<f32>,
    // The blur radius, and whether the shadow is inset.
    @location(10) @interpolate(flat) blur_radius_and_inset: vec2<f32>,
    @location(11) local_position: vec2<f32>,
    @location(12) clip_distances: vec4<f32>,
    // See `projection_matrix`; set only when transformed with perspective.
    @location(13) @interpolate(flat) projection_matrix: vec4<f32>,
    @location(14) @interpolate(flat) projection_row: vec3<f32>,
}

struct PreparedBlurredRoundedRect {
    shape: vec4<f32>,
    r1: vec4<f32>,
    exponent: vec4<f32>,
    scale: vec4<f32>,
}

fn erf7(input: f32) -> f32 {
    let x = clamp(input, -10.0, 10.0) * (2.0 / sqrt(M_PI_F));
    let xx = x * x;
    let y = x + (0.24295 + (0.03395 + 0.0104 * xx) * xx) * (x * xx);
    return y / sqrt(1.0 + y * y);
}

// Raph Levien's blurred rounded rectangle approximation, whose blur s is sigma * sqrt(2):
// https://raphlinus.github.io/graphics/2020/04/21/blurred-rounded-rects.html
fn prepare_blurred_rounded_rect(size: vec2<f32>, corner_radii: Corners, sigma: f32) -> PreparedBlurredRoundedRect {
    let s = max(sigma * sqrt(2.0), 1e-6);
    let s_inv = 1.0 / s;
    let min_edge = min(size.x, size.y);
    let r_max = 0.5 * min_edge;
    let radii = vec4<f32>(corner_radii.top_left, corner_radii.top_right,
                          corner_radii.bottom_right, corner_radii.bottom_left);
    let r0 = min(sqrt(radii * radii + 1.15 * 1.15 * s * s), vec4<f32>(r_max));
    let r1 = min(sqrt(radii * radii + 4.0 * s * s), vec4<f32>(r_max));

    let half_extent = 0.5 * s_inv * size;
    let delta = 1.25 * s * (exp(-half_extent.x * half_extent.x) - exp(-half_extent.y * half_extent.y));
    let adjusted_size = vec2<f32>(size.x + min(delta, 0.0), size.y - max(delta, 0.0));
    let peak = s_inv * 0.5 * (max(adjusted_size.x, adjusted_size.y) - 0.5 * radii);

    var output: PreparedBlurredRoundedRect;
    output.shape = vec4<f32>(0.5 * adjusted_size, s_inv, min_edge);
    output.r1 = r1;
    output.exponent = 2.0 * r1 / r0;
    output.scale = 0.5 * vec4<f32>(erf7(peak.x), erf7(peak.y), erf7(peak.z), erf7(peak.w));
    return output;
}

fn pick_corner(center_to_point: vec2<f32>, values: vec4<f32>) -> f32 {
    return pick_corner_radius(center_to_point, Corners(values.x, values.y, values.z, values.w));
}

fn blurred_rounded_rect(center_to_point: vec2<f32>, prepared: PreparedBlurredRoundedRect) -> f32 {
    let r1 = pick_corner(center_to_point, prepared.r1);
    let exponent = pick_corner(center_to_point, prepared.exponent);
    let scale = pick_corner(center_to_point, prepared.scale);
    let s_inv = prepared.shape.z;
    let min_edge = prepared.shape.w;

    let p0 = abs(center_to_point) - (prepared.shape.xy - r1);
    let p1 = max(p0, vec2<f32>(0.0));
    var d_pos: f32;
    if (p1.x > 0.0 && p1.y > 0.0) {
        d_pos = pow(pow(p1.x, exponent) + pow(p1.y, exponent), 1.0 / exponent);
    } else {
        d_pos = p1.x + p1.y;
    }

    let d_neg = min(max(p0.x, p0.y), 0.0);
    let d = d_pos + d_neg - r1;
    return scale * (erf7(s_inv * (min_edge + d)) - erf7(s_inv * d));
}

@vertex
fn vs_shadow(@builtin(vertex_index) vertex_id: u32, @builtin(instance_index) instance_id: u32) -> ShadowVarying {
    let unit_vertex = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
    var shadow = load_shadow(instance_id);

    var out = ShadowVarying();
    var scale = vec2<f32>(1.0);
    if (is_projective(shadow.transformation)) {
        // Blurred in local space, which is where CSS blurs a transformed element's shadow; hard
        // edges are antialiased per fragment, like quads'.
        let transformed = projective_vertex(unit_vertex, shadow.bounds, shadow.content_mask,
            shadow.transformation);
        out.position = transformed.position;
        out.local_position = transformed.local_position;
        out.clip_distances = transformed.clip_distances;
        out.shadow_id = instance_id | TRANSFORMED_PRIMITIVE_FLAG | PROJECTIVE_PRIMITIVE_FLAG;
        out.projection_matrix = projection_matrix(shadow.transformation);
        out.projection_row = projection_row(shadow.transformation);
    } else if (is_transformed(shadow.transformation)) {
        let transformed = transformed_vertex(unit_vertex, shadow.bounds, shadow.content_mask,
            shadow.transformation);
        out.position = transformed.position;
        out.local_position = transformed.local_position;
        out.clip_distances = transformed.clip_distances;
        out.shadow_id = instance_id | TRANSFORMED_PRIMITIVE_FLAG;
        scale = transformed.scale;
    } else {
        let clipped = clip_to_mask(unit_vertex, shadow.bounds, shadow.content_mask);
        out.position = to_device_position_impl(clipped.position);
        out.clip_distances = vec4<f32>(1.0);
        out.shadow_id = instance_id;
    }
    out.color = hsla_to_rgba(shadow.color);
    let shape_corner_radii =
        vec4_to_corners(corners_to_vec4(shadow.shape_corner_radii) * radius_scale(scale));
    let blur_radius = shadow.blur_radius * sqrt(scale.x * scale.y);
    let blur = prepare_blurred_rounded_rect(shadow.shape_bounds.size * scale, shape_corner_radii,
                                            blur_radius);
    out.blur_shape = blur.shape;
    out.blur_r1 = blur.r1;
    out.blur_exponent = blur.exponent;
    out.blur_scale = blur.scale;
    out.bounds = scale_bounds(shadow.bounds, scale);
    out.corner_radii = corners_to_vec4(shadow.corner_radii) * radius_scale(scale);
    out.shape_bounds = scale_bounds(shadow.shape_bounds, scale);
    out.shape_corner_radii = corners_to_vec4(shape_corner_radii);
    out.blur_radius_and_inset = vec2<f32>(blur_radius, f32(shadow.inset));
    return out;
}

@fragment
fn fs_shadow(input: ShadowVarying) -> @location(0) vec4<f32> {
    if (is_clipped(input.clip_distances)) {
        return vec4<f32>(0.0);
    }
    let position = shading_position(input.shadow_id, device_xy(input.position), input.local_position);
    var shadow: Shadow;
    shadow.blur_radius = input.blur_radius_and_inset.x;
    shadow.inset = u32(input.blur_radius_and_inset.y);
    shadow.bounds = Bounds(input.bounds.xy, input.bounds.zw);
    shadow.corner_radii = vec4_to_corners(input.corner_radii);
    shadow.shape_bounds = Bounds(input.shape_bounds.xy, input.shape_bounds.zw);
    shadow.shape_corner_radii = vec4_to_corners(input.shape_corner_radii);

    var alpha: f32;
    if (shadow.blur_radius == 0.0) {
        var distance = quad_sdf(position, shadow.shape_bounds, shadow.shape_corner_radii);
        if ((input.shadow_id & PROJECTIVE_PRIMITIVE_FLAG) != 0u) {
            distance *= projective_scale(input.projection_matrix, input.projection_row,
                device_xy(input.position), position, rounded_rect_normal(position, input.shape_bounds,
                input.shape_corner_radii));
        }
        alpha = saturate(0.5 - distance);
    } else {
        let center = shadow.shape_bounds.origin + shadow.shape_bounds.size / 2.0;
        let blur = PreparedBlurredRoundedRect(input.blur_shape, input.blur_r1,
                                              input.blur_exponent, input.blur_scale);
        alpha = blurred_rounded_rect(position - center, blur);
    }

    if (shadow.inset != 0u) {
        // The inset shadow is the complement of the (blurred) hole rect, clipped to the element.
        // `saturate(0.5 - d)` gives a 1-pixel antialiased edge: d <= -0.5 -> 1, d >= 0.5 -> 0.
        alpha = 1.0 - alpha;
        var element_distance = quad_sdf(position, shadow.bounds, shadow.corner_radii);
        if ((input.shadow_id & PROJECTIVE_PRIMITIVE_FLAG) != 0u) {
            element_distance *= projective_scale(input.projection_matrix, input.projection_row,
                device_xy(input.position), position, rounded_rect_normal(position, input.bounds,
                input.corner_radii));
        }
        alpha *= saturate(0.5 - element_distance);
    }

    return blend_color(input.color, alpha);
}

// --- path tiles --- //

struct PathTile {
    paint: u32,
    curve_start: u32,
    curve_count: u32,
    backdrop: i32,
    top_left: vec2<f32>,
    bottom_right: vec2<f32>,
    reference: vec2<f32>,
    curves_top_left: vec2<f32>,
    curves_bottom_right: vec2<f32>,
}

struct PathCurve {
    p0: vec2<f32>,
    p1: vec2<f32>,
    a: vec2<f32>,
    b: vec2<f32>,
    sign: f32,
    pad: u32,
}

struct PathPaint {
    bounds: Bounds,
    content_mask: Bounds,
    color: Background,
    even_odd: u32,
    clip_even_odd: u32,
    clip_curve_start: u32,
    clip_curve_count: u32,
}

struct PathTileVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) tile_id: u32,
    // Inter-stage values can't be structs, so `PreparedBackground` is flattened.
    @location(1) @interpolate(flat) background_color0: vec4<f32>,
    @location(2) @interpolate(flat) background_color1: vec4<f32>,
    @location(3) @interpolate(flat) background_tag: u32,
    @location(4) @interpolate(flat) curve_box: vec4<f32>,
}

@vertex
fn vs_path_tile(@builtin(vertex_index) vertex_id: u32, @builtin(instance_index) instance_id: u32) -> PathTileVarying {
    let tile = load_path_tile(instance_id);
    let paint = load_path_paint(tile.paint);

    let mask_top_left = paint.content_mask.origin;
    let mask_bottom_right = paint.content_mask.origin + paint.content_mask.size;
    let top_left = clamp(tile.top_left, mask_top_left, mask_bottom_right);
    let bottom_right = clamp(tile.bottom_right, top_left, mask_bottom_right);
    let position = vec2<f32>(
        select(top_left.x, bottom_right.x, (vertex_id & 1u) != 0u),
        select(top_left.y, bottom_right.y, (vertex_id & 2u) != 0u),
    );

    var out = PathTileVarying();
    out.position = to_device_position_impl(position);
    out.tile_id = instance_id;
    out.curve_box = vec4<f32>(tile.curves_top_left, tile.curves_bottom_right);
    if (paint.clip_curve_count != 0u) {
        // No pixel is inside for sure: the clip decides.
        out.curve_box = vec4<f32>(-1e30, -1e30, 1e30, 1e30);
    }
    let background = prepare_background(paint.color);
    out.background_color0 = background.color0;
    out.background_color1 = background.color1;
    out.background_tag = background.tag;
    return out;
}

// Solves a*t^2 + b*t + c = 0 for the root in [0, 1] on a monotone piece.
fn monotone_quadratic_root(a: f32, b: f32, c: f32, direction: f32) -> f32 {
    let discriminant = max(b * b - 4.0 * a * c, 0.0);
    let denominator = b + direction * sqrt(discriminant);
    if (denominator == 0.0) {
        return 0.0;
    }
    return saturate(-2.0 * c / denominator);
}

// Coverage estimate adapted from https://github.com/EricLengyel/Slug/blob/be3c13eb7d63f9e8aa5c583e42d92c374cb91d98/SlugPixelShader.hlsl
// Copyright (c) 2017 Eric Lengyel.
// Licensed under the MIT license.

// Accumulates the curve's winding along the pixel's leftward and upward rays. Like Slug, a crossing
// within half a pixel of the center counts fractionally.
fn add_curve_winding(curve: PathCurve, center: vec2<f32>, winding: ptr<function, vec2<f32>>,
    weight: ptr<function, vec2<f32>>) {
    let min_x = min(curve.p0.x, curve.p1.x);
    let max_x = max(curve.p0.x, curve.p1.x);

    if (curve.p0.y <= center.y && center.y < curve.p1.y) {
        if (max_x <= center.x - 0.5) {
            (*winding).x += curve.sign;
        } else {
            let t = monotone_quadratic_root(curve.a.y, curve.b.y, curve.p0.y - center.y, 1.0);
            let x = (curve.a.x * t + curve.b.x) * t + curve.p0.x;
            let distance = center.x - x;
            (*winding).x += curve.sign * saturate(distance + 0.5);
            (*weight).x = max((*weight).x, saturate(1.0 - 2.0 * abs(distance)));
        }
    }

    if (min_x <= center.x && center.x < max_x) {
        let direction = select(-1.0, 1.0, curve.p1.x > curve.p0.x);
        if (curve.p1.y <= center.y - 0.5) {
            (*winding).y -= curve.sign * direction;
        } else if (curve.p0.y < center.y + 0.5) {
            let t = monotone_quadratic_root(curve.a.x, curve.b.x, curve.p0.x - center.x, direction);
            let y = (curve.a.y * t + curve.b.y) * t + curve.p0.y;
            let distance = center.y - y;
            (*winding).y -= curve.sign * direction * saturate(distance + 0.5);
            (*weight).y = max((*weight).y, saturate(1.0 - 2.0 * abs(distance)));
        }
    }
}

// The backdrop gives the unlisted curves' winding along a leftward ray from the tile's reference
// corner. We need it at the current pixel, along both leftward and upward rays. Because paths are
// closed, chains of unlisted curves can only begin or end where a listed curve does. So, we can
// compute the winding at the current pixel by correcting the backdrop for each listed endpoint
// between its ray and the pixel.
fn correct_for_endpoint(endpoint: vec2<f32>, step: f32, reference: vec2<f32>, center: vec2<f32>,
    winding: ptr<function, vec2<f32>>) {
    if (endpoint.x <= reference.x) {
        (*winding).x -= step * (f32(endpoint.y <= center.y) - f32(endpoint.y <= reference.y));
    }
    if (endpoint.y <= reference.y && endpoint.x <= center.x) {
        (*winding).y += step;
    }
}

// Weights the winding computed by each ray by its nearest crossing's distance from the pixel
// center, using Slug's technique, and applies the fill rule.
fn path_coverage(winding: vec2<f32>, weight: vec2<f32>, even_odd: u32) -> f32 {
    let coverage = max(
        abs(dot(winding, weight)) / max(weight.x + weight.y, 1.0 / 65536.0),
        min(abs(winding.x), abs(winding.y)));
    if (even_odd != 0u) {
        return 1.0 - abs(1.0 - fract(coverage * 0.5) * 2.0);
    }
    return saturate(coverage);
}

@fragment
fn fs_path_tile(input: PathTileVarying) -> @location(0) vec4<f32> {
    let center = floor(device_xy(input.position)) + 0.5;
    if (input.background_tag == 0u
        && (any(center < input.curve_box.xy) || any(center > input.curve_box.zw))) {
        return blend_color(input.background_color0, 1.0);
    }
    let tile = load_path_tile(input.tile_id);
    let paint = load_path_paint(tile.paint);

    var winding = vec2<f32>(f32(tile.backdrop));
    var weight = vec2<f32>(0.0);
    for (var i = 0u; i < tile.curve_count; i++) {
        let curve = load_path_curve(tile.curve_start + i);
        if (min(curve.p0.x, curve.p1.x) >= center.x + 0.5) {
            break;
        }
        if (curve.p0.y < center.y + 0.5) {
            add_curve_winding(curve, center, &winding, &weight);
            correct_for_endpoint(curve.p0, curve.sign, tile.reference, center, &winding);
            correct_for_endpoint(curve.p1, -curve.sign, tile.reference, center, &winding);
        }
    }

    var coverage = path_coverage(winding, weight, paint.even_odd);
    if (coverage != 0.0 && paint.clip_curve_count != 0u) {
        // An SVG clip path lists all its curves, so its winding starts at zero.
        var clip_winding = vec2<f32>(0.0);
        var clip_weight = vec2<f32>(0.0);
        for (var i = 0u; i < paint.clip_curve_count; i++) {
            let curve = load_path_curve(paint.clip_curve_start + i);
            if (curve.p0.y < center.y + 0.5) {
                add_curve_winding(curve, center, &clip_winding, &clip_weight);
            }
        }
        coverage *= path_coverage(clip_winding, clip_weight, paint.clip_even_odd);
    }

    if (coverage == 0.0) {
        return vec4<f32>(0.0);
    }

    let prepared = PreparedBackground(input.background_color0, input.background_color1,
        input.background_tag);
    let color = background_color(prepared, paint.color, paint.bounds, device_xy(input.position));
    return blend_color(color, coverage);
}

// --- underlines --- //

struct Underline {
    order: u32,
    wave_thickness: f32,
    bounds: Bounds,
    content_mask: Bounds,
    color: Hsla,
    thickness: f32,
    wavy: u32,
    transformation: TransformationMatrix,
}


struct UnderlineVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    @location(1) @interpolate(flat) underline_id: u32,
    // What the fragment stage needs of the instance, so that it doesn't read the
    // instance again for every pixel: where instances travel in a texture, that is a
    // dozen texel fetches a pixel, the costliest thing a frame does on a mobile GPU.
    @location(2) @interpolate(flat) bounds: vec4<f32>,
    // The thickness, and the wave's thickness in device pixels.
    @location(3) @interpolate(flat) thicknesses: vec2<f32>,
    @location(4) local_position: vec2<f32>,
    @location(5) clip_distances: vec4<f32>,
    // See `projection_matrix`; set only when transformed with perspective.
    @location(6) @interpolate(flat) projection_matrix: vec4<f32>,
    @location(7) @interpolate(flat) projection_row: vec3<f32>,
}

@vertex
fn vs_underline(@builtin(vertex_index) vertex_id: u32, @builtin(instance_index) instance_id: u32) -> UnderlineVarying {
    let unit_vertex = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
    let underline = load_underline(instance_id);

    var out = UnderlineVarying();
    out.color = hsla_to_rgba(underline.color);
    if (is_projective(underline.transformation)) {
        let transformed = projective_vertex(unit_vertex, underline.bounds,
            underline.content_mask, underline.transformation);
        out.position = transformed.position;
        out.local_position = transformed.local_position;
        out.clip_distances = transformed.clip_distances;
        out.underline_id = instance_id | TRANSFORMED_PRIMITIVE_FLAG | PROJECTIVE_PRIMITIVE_FLAG;
        out.bounds = vec4<f32>(underline.bounds.origin, underline.bounds.size);
        let wave_thickness = select(0.0, underline.wave_thickness, underline.wavy != 0u);
        out.thicknesses = vec2<f32>(underline.thickness, wave_thickness);
        out.projection_matrix = projection_matrix(underline.transformation);
        out.projection_row = projection_row(underline.transformation);
    } else if (is_transformed(underline.transformation)) {
        let transformed = transformed_vertex(unit_vertex, underline.bounds,
            underline.content_mask, underline.transformation);
        out.position = transformed.position;
        out.local_position = transformed.local_position;
        out.clip_distances = transformed.clip_distances;
        out.underline_id = instance_id | TRANSFORMED_PRIMITIVE_FLAG;
        let scale = transformed.scale;
        out.bounds = scale_bounds(underline.bounds, scale);
        // A wave without height is a straight line, antialiased on its long edges.
        let wave_thickness = select(0.0, underline.wave_thickness, underline.wavy != 0u);
        out.thicknesses = vec2<f32>(underline.thickness, wave_thickness) * scale.y;
    } else {
        let clipped = clip_to_mask(unit_vertex, underline.bounds, underline.content_mask);
        out.position = to_device_position_impl(clipped.position);
        out.clip_distances = vec4<f32>(1.0);
        out.underline_id = instance_id | select(0u, SIMPLE_PRIMITIVE_FLAG, underline.wavy == 0u);
        out.bounds = vec4<f32>(underline.bounds.origin, underline.bounds.size);
        out.thicknesses = vec2<f32>(underline.thickness, underline.wave_thickness);
    }
    return out;
}

@fragment
fn fs_underline(input: UnderlineVarying) -> @location(0) vec4<f32> {
    const WAVE_FREQUENCY: f32 = 2.0;
    const WAVE_HEIGHT_RATIO: f32 = 0.8;

    if ((input.underline_id & SIMPLE_PRIMITIVE_FLAG) != 0u) {
        return blend_color(input.color, input.color.a);
    }
    if (is_clipped(input.clip_distances)) {
        return vec4<f32>(0.0);
    }
    var position = shading_position(input.underline_id, device_xy(input.position), input.local_position);
    var bounds = input.bounds;
    var thicknesses = input.thicknesses;
    if ((input.underline_id & PROJECTIVE_PRIMITIVE_FLAG) != 0u) {
        let scale = projective_scale(input.projection_matrix, input.projection_row,
            device_xy(input.position), position, vec2<f32>(0.0, 1.0));
        position *= scale;
        bounds *= scale;
        thicknesses *= scale;
    }

    var underline: Underline;
    underline.bounds = Bounds(bounds.xy, bounds.zw);
    underline.thickness = thicknesses.x;
    underline.wave_thickness = thicknesses.y;
    let half_thickness = underline.thickness * 0.5;

    let st = (position - underline.bounds.origin) / underline.bounds.size.y - vec2<f32>(0.0, 0.5);
    let frequency = M_PI_F * WAVE_FREQUENCY * underline.wave_thickness / underline.bounds.size.y;
    let amplitude = (underline.wave_thickness * WAVE_HEIGHT_RATIO) / underline.bounds.size.y;

    let sine = sin(st.x * frequency) * amplitude;
    let dSine = cos(st.x * frequency) * amplitude * frequency;
    let distance = (st.y - sine) / sqrt(1.0 + dSine * dSine);
    let distance_in_pixels = distance * underline.bounds.size.y;
    let distance_from_top_border = distance_in_pixels - half_thickness;
    let distance_from_bottom_border = distance_in_pixels + half_thickness;
    var alpha = saturate(0.5 - max(-distance_from_bottom_border, distance_from_top_border));
    if ((input.underline_id & TRANSFORMED_PRIMITIVE_FLAG) != 0u) {
        // Transformed geometry reaches past the ends, which are antialiased here.
        let past_ends = max(underline.bounds.origin.x - position.x,
            position.x - underline.bounds.origin.x - underline.bounds.size.x);
        alpha *= saturate(0.5 - past_ends);
    }
    return blend_color(input.color, alpha * input.color.a);
}

// --- monochrome sprites --- //

struct MonochromeSprite {
    order: u32,
    pad: u32,
    tile: AtlasTile,
    bounds: Bounds,
    content_mask: Bounds,
    color: Hsla,
    transformation: TransformationMatrix,
}


struct MonoSpriteVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) tile_position: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
    @location(2) @interpolate(flat) tile_texel_centers: vec4<f32>,
    @location(3) clip_distances: vec4<f32>,
}

@vertex
fn vs_mono_sprite(@builtin(vertex_index) vertex_id: u32, @builtin(instance_index) instance_id: u32) -> MonoSpriteVarying {
    let unit_vertex = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
    let sprite = load_mono_sprite(instance_id);

    var out = MonoSpriteVarying();
    // Outset where the glyph's edges can lie between pixels: they show in the ones outside, too.
    var local_unit_vertex = unit_vertex;
    if (is_projective(sprite.transformation)) {
        let transformed = projective_vertex(unit_vertex, sprite.bounds, sprite.content_mask,
            sprite.transformation);
        out.position = transformed.position;
        out.clip_distances = transformed.clip_distances;
        local_unit_vertex =
            (transformed.local_position - sprite.bounds.origin) / sprite.bounds.size;
    } else if (is_transformed(sprite.transformation)) {
        let transformed = transformed_vertex(unit_vertex, sprite.bounds, sprite.content_mask,
            sprite.transformation);
        out.position = transformed.position;
        out.clip_distances = transformed.clip_distances;
        local_unit_vertex = (transformed.local_position / transformed.scale
            - sprite.bounds.origin) / sprite.bounds.size;
    } else {
        out.position = to_device_position(unit_vertex, sprite.bounds);
        out.clip_distances = distance_from_clip_rect_impl(
            unit_vertex * sprite.bounds.size + sprite.bounds.origin, sprite.content_mask);
    }

    out.tile_position = to_tile_position(local_unit_vertex, sprite.tile);
    out.color = hsla_to_rgba(sprite.color);
    out.tile_texel_centers = tile_texel_centers(sprite.tile);
    return out;
}

@fragment
fn fs_mono_sprite(input: MonoSpriteVarying) -> @location(0) vec4<f32> {
    // A sprite drawn bigger than its tile, or rotated, samples past its outermost texel centers.
    let tile_position = clamp(
        input.tile_position, input.tile_texel_centers.xy, input.tile_texel_centers.zw);
    // Around the tile is nothing, which its outermost texels blend into as they do with each other.
    let atlas_size = vec2<f32>(textureDimensions(t_sprite, 0));
    let past_centers = abs(input.tile_position - tile_position) * atlas_size;
    let within = saturate(1.0 - past_centers);
    let sample = textureSample(t_sprite, s_sprite, tile_position).r * within.x * within.y;
    let alpha_corrected = apply_contrast_and_gamma_correction(sample, input.color.rgb, gamma_params.grayscale_enhanced_contrast, gamma_params.gamma_ratios);

    // Alpha clip after using the derivatives.
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    return blend_color(input.color, alpha_corrected);
}

// --- polychrome sprites --- //

struct PolychromeSprite {
    order: u32,
    pad: u32,
    tile: AtlasTile,
    grayscale: u32,
    opacity: f32,
    bounds: Bounds,
    content_mask: Bounds,
    corner_radii: Corners,
    transformation: TransformationMatrix,
}


struct PolySpriteVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) tile_position: vec2<f32>,
    @location(1) @interpolate(flat) sprite_id: u32,
    @location(2) @interpolate(flat) opacity: f32,
    @location(3) @interpolate(flat) tile_texel_centers: vec4<f32>,
    // What the fragment stage needs of the instance, so that it doesn't read the
    // instance again for every pixel: where instances travel in a texture, that is a
    // dozen texel fetches a pixel, the costliest thing a frame does on a mobile GPU.
    @location(4) @interpolate(flat) bounds: vec4<f32>,
    @location(5) @interpolate(flat) corner_radii: vec4<f32>,
    @location(6) @interpolate(flat) grayscale: u32,
    @location(7) local_position: vec2<f32>,
    @location(8) clip_distances: vec4<f32>,
    // See `projection_matrix`; set only when transformed with perspective.
    @location(9) @interpolate(flat) projection_matrix: vec4<f32>,
    @location(10) @interpolate(flat) projection_row: vec3<f32>,
}

// The texture coordinates of the centers of a tile's first and last texels. Sampling between
// them never reaches past the tile, so filtering doesn't blend in what's next to it in the atlas.
fn tile_texel_centers(tile: AtlasTile) -> vec4<f32> {
    let atlas_size = vec2<f32>(textureDimensions(t_sprite, 0));
    let first = vec2<f32>(tile.bounds.origin) + 0.5;
    let last = vec2<f32>(tile.bounds.origin) + vec2<f32>(tile.bounds.size) - 0.5;
    return vec4<f32>(first, last) / atlas_size.xyxy;
}

@vertex
fn vs_poly_sprite(@builtin(vertex_index) vertex_id: u32, @builtin(instance_index) instance_id: u32) -> PolySpriteVarying {
    let unit_vertex = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
    let sprite = load_poly_sprite(instance_id);

    var out = PolySpriteVarying();
    var scale = vec2<f32>(1.0);
    if (is_projective(sprite.transformation)) {
        let transformed = projective_vertex(unit_vertex, sprite.bounds, sprite.content_mask,
            sprite.transformation);
        out.position = transformed.position;
        out.local_position = transformed.local_position;
        out.clip_distances = transformed.clip_distances;
        out.tile_position = to_tile_position(
            (transformed.local_position - sprite.bounds.origin) / sprite.bounds.size, sprite.tile);
        out.sprite_id = instance_id | TRANSFORMED_PRIMITIVE_FLAG | PROJECTIVE_PRIMITIVE_FLAG;
        out.projection_matrix = projection_matrix(sprite.transformation);
        out.projection_row = projection_row(sprite.transformation);
    } else if (is_transformed(sprite.transformation)) {
        let transformed = transformed_vertex(unit_vertex, sprite.bounds, sprite.content_mask,
            sprite.transformation);
        out.position = transformed.position;
        out.local_position = transformed.local_position;
        out.clip_distances = transformed.clip_distances;
        scale = transformed.scale;
        let local_unit_vertex =
            (transformed.local_position / scale - sprite.bounds.origin) / sprite.bounds.size;
        out.tile_position = to_tile_position(local_unit_vertex, sprite.tile);
        // Shaded with the rounded rectangle's distance, which antialiases the edges.
        out.sprite_id = instance_id | TRANSFORMED_PRIMITIVE_FLAG;
    } else {
        let clipped = clip_to_mask(unit_vertex, sprite.bounds, sprite.content_mask);
        out.position = to_device_position_impl(clipped.position);
        out.clip_distances = vec4<f32>(1.0);
        out.tile_position = to_tile_position(clipped.unit_vertex, sprite.tile);
        let simple = !has_rounded_corners(sprite.corner_radii) && sprite.grayscale == 0u;
        out.sprite_id = instance_id | select(0u, SIMPLE_PRIMITIVE_FLAG, simple);
    }
    out.opacity = sprite.opacity;
    out.tile_texel_centers = tile_texel_centers(sprite.tile);
    out.bounds = scale_bounds(sprite.bounds, scale);
    out.corner_radii = corners_to_vec4(sprite.corner_radii) * radius_scale(scale);
    out.grayscale = sprite.grayscale;
    return out;
}

@fragment
fn fs_poly_sprite(input: PolySpriteVarying) -> @location(0) vec4<f32> {
    // An image drawn bigger than it is samples past its outermost texel centers.
    let tile_position = clamp(
        input.tile_position, input.tile_texel_centers.xy, input.tile_texel_centers.zw);
    var color = textureSample(t_sprite, s_sprite, tile_position);
    if ((input.sprite_id & SIMPLE_PRIMITIVE_FLAG) != 0u) {
        return blend_color(color, input.opacity);
    }
    if (is_clipped(input.clip_distances)) {
        return vec4<f32>(0.0);
    }

    if (input.grayscale != 0u) {
        color = vec4<f32>(vec3<f32>(dot(color.rgb, GRAYSCALE_FACTORS)), color.a);
    }
    var position = shading_position(input.sprite_id, device_xy(input.position), input.local_position);
    var bounds = input.bounds;
    var corner_radii = input.corner_radii;
    if ((input.sprite_id & PROJECTIVE_PRIMITIVE_FLAG) != 0u) {
        let scale = projective_scale(input.projection_matrix, input.projection_row,
            device_xy(input.position), position, rounded_rect_normal(position, bounds, corner_radii));
        position *= scale;
        bounds *= scale;
        corner_radii *= scale;
    }
    let distance = quad_sdf(position, Bounds(bounds.xy, bounds.zw),
        vec4_to_corners(corner_radii));
    return blend_color(color, input.opacity * saturate(0.5 - distance));
}

// --- surfaces --- //

struct SurfaceParams {
    bounds: Bounds,
    content_mask: Bounds,
}

@group(1) @binding(0) var<uniform> surface_locals: SurfaceParams;
@group(1) @binding(1) var t_y: texture_2d<f32>;
@group(1) @binding(2) var t_cb_cr: texture_2d<f32>;
@group(1) @binding(3) var s_surface: sampler;

const ycbcr_to_RGB = mat4x4<f32>(
    vec4<f32>( 1.0000f,  1.0000f,  1.0000f, 0.0),
    vec4<f32>( 0.0000f, -0.3441f,  1.7720f, 0.0),
    vec4<f32>( 1.4020f, -0.7141f,  0.0000f, 0.0),
    vec4<f32>(-0.7010f,  0.5291f, -0.8860f, 1.0),
);

struct SurfaceVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) texture_position: vec2<f32>,
}

@vertex
fn vs_surface(@builtin(vertex_index) vertex_id: u32) -> SurfaceVarying {
    let unit_vertex = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));

    var out = SurfaceVarying();
    let clipped = clip_to_mask(unit_vertex, surface_locals.bounds, surface_locals.content_mask);
    out.position = to_device_position_impl(clipped.position);
    // The whole texture is copied, so sample at the vertex's position within the unclipped bounds.
    out.texture_position = clipped.unit_vertex;
    return out;
}

@fragment
fn fs_surface(input: SurfaceVarying) -> @location(0) vec4<f32> {
    let y_cb_cr = vec4<f32>(
        textureSampleLevel(t_y, s_surface, input.texture_position, 0.0).r,
        textureSampleLevel(t_cb_cr, s_surface, input.texture_position, 0.0).rg,
        1.0);

    return ycbcr_to_RGB * y_cb_cr;
}
