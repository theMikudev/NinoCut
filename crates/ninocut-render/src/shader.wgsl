// Shared WGSL shaders for the headless 2D renderer.
//
// Every pass is a full-screen triangle over an RGBA16F straight-alpha linear
// working texture (the final pass converts to RGBA8 sRGB). All compositing,
// gradients, paths, masks, and effects are evaluated in shader code so the
// GPU path follows the CPU reference semantics deterministically without
// fixed-function blend-mode differences.

struct ShaderUniform {
    region: vec4<f32>,
    target_info: vec4<f32>,
    bounds: vec4<f32>,
    color: vec4<f32>,
    inv_m: vec4<f32>,
    inv_t: vec4<f32>,
    clip: vec4<f32>,
    params: vec4<f32>,
    gradient: vec4<f32>,
    source_region: vec4<f32>,
    target_region: vec4<f32>,
    support: vec4<f32>,
    flags_f: vec4<f32>,
    flags_u: vec4<u32>,
    flags_u2: vec4<u32>,
    flags_u3: vec4<u32>,
    flags_u4: vec4<u32>,
    local_clip: vec4<f32>,
    local_clip_radii: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: ShaderUniform;
@group(0) @binding(1) var tex_a: texture_2d<f32>;
@group(0) @binding(2) var tex_b: texture_2d<f32>;
@group(0) @binding(3) var tex_c: texture_2d<f32>;

struct FragmentIn {
    @builtin(position) position: vec4<f32>,
};

struct VertexOut {
    @builtin(position) position: vec4<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> VertexOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var vertex_output: VertexOut;
    vertex_output.position = vec4<f32>(positions[index], 0.0, 1.0);
    return vertex_output;
}

fn pos_inf() -> f32 {
    return bitcast<f32>(0x7f800000u);
}

fn is_finite_f32(value: f32) -> bool {
    return abs(value) < bitcast<f32>(0x7f800000u);
}

fn blend_channel(dst: f32, src: f32, mode: u32) -> f32 {
    if (mode == 1u) {
        return dst * src;
    }
    if (mode == 2u) {
        return dst + src - dst * src;
    }
    if (mode == 3u) {
        return min(dst + src, 1.0);
    }
    if (mode == 4u) {
        if (dst <= 0.5) {
            return 2.0 * dst * src;
        }
        return 1.0 - 2.0 * (1.0 - dst) * (1.0 - src);
    }
    return src;
}

fn composite(dst: vec4<f32>, src: vec4<f32>, mode: u32) -> vec4<f32> {
    let source_alpha = clamp(src.a, 0.0, 1.0);
    let destination_alpha = clamp(dst.a, 0.0, 1.0);
    if (source_alpha <= 0.0) {
        return dst;
    }
    let output_alpha = source_alpha + destination_alpha * (1.0 - source_alpha);
    if (output_alpha <= 0.0) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    let red_blended = blend_channel(dst.r, src.r, mode);
    let green_blended = blend_channel(dst.g, src.g, mode);
    let blue_blended = blend_channel(dst.b, src.b, mode);
    let red_mixed = (1.0 - destination_alpha) * src.r + destination_alpha * red_blended;
    let green_mixed = (1.0 - destination_alpha) * src.g + destination_alpha * green_blended;
    let blue_mixed = (1.0 - destination_alpha) * src.b + destination_alpha * blue_blended;
    let red = (source_alpha * red_mixed + destination_alpha * (1.0 - source_alpha) * dst.r) / output_alpha;
    let green = (source_alpha * green_mixed + destination_alpha * (1.0 - source_alpha) * dst.g) / output_alpha;
    let blue = (source_alpha * blue_mixed + destination_alpha * (1.0 - source_alpha) * dst.b) / output_alpha;
    return vec4<f32>(
        clamp(red, 0.0, 1.0),
        clamp(green, 0.0, 1.0),
        clamp(blue, 0.0, 1.0),
        clamp(output_alpha, 0.0, 1.0),
    );
}

@fragment
fn fs_fill(frag: FragmentIn) -> @location(0) vec4<f32> {
    return vec4<f32>(u.color.r, u.color.g, u.color.b, u.color.a);
}

fn rounded_box_distance(point: vec2<f32>, half_size: vec2<f32>, requested_radius: f32) -> f32 {
    if (!(half_size.x > 0.0) || !(half_size.y > 0.0)) {
        return pos_inf();
    }
    let radius = clamp(requested_radius, 0.0, min(half_size.x, half_size.y));
    let q = abs(point) - half_size + vec2<f32>(radius, radius);
    let outside = max(q, vec2<f32>(0.0));
    return length(outside) + min(max(q.x, q.y), 0.0) - radius;
}

fn rounded_box_radii_distance(
    point: vec2<f32>,
    half_size: vec2<f32>,
    radii: vec4<f32>,
) -> f32 {
    if (!(half_size.x > 0.0) || !(half_size.y > 0.0)) {
        return pos_inf();
    }
    var requested = radii.x;
    if (point.x >= 0.0) {
        if (point.y >= 0.0) {
            requested = radii.z;
        } else {
            requested = radii.y;
        }
    } else if (point.y >= 0.0) {
        requested = radii.w;
    }
    var radius = 0.0;
    if (is_finite_f32(requested)) {
        radius = clamp(requested, 0.0, min(half_size.x, half_size.y));
    }
    let q = abs(point) - half_size + vec2<f32>(radius, radius);
    let outside = max(q, vec2<f32>(0.0));
    return length(outside) + min(max(q.x, q.y), 0.0) - radius;
}

fn ellipse_distance(point: vec2<f32>, half_size: vec2<f32>) -> f32 {
    if (!(half_size.x > 0.0) || !(half_size.y > 0.0)) {
        return pos_inf();
    }
    let rx2 = half_size.x * half_size.x;
    let ry2 = half_size.y * half_size.y;
    let nx = point.x / half_size.x;
    let ny = point.y / half_size.y;
    let implicit = nx * nx + ny * ny - 1.0;
    let gx = 2.0 * point.x / rx2;
    let gy = 2.0 * point.y / ry2;
    let gradient = length(vec2<f32>(gx, gy));
    if (gradient > 1.0e-6) {
        return implicit / gradient;
    }
    if (implicit < 0.0) {
        return -1.0;
    }
    return 1.0;
}

fn coverage_from_distance(distance: f32, stroke_width: f32) -> f32 {
    if (distance != distance || !is_finite_f32(stroke_width)) {
        return 0.0;
    }
    let outer = clamp(0.5 - distance, 0.0, 1.0);
    if (stroke_width <= 0.0) {
        return outer;
    }
    let inner = clamp(0.5 - distance - stroke_width, 0.0, 1.0);
    return clamp(outer - inner, 0.0, 1.0);
}

fn point_segment_distance(x: f32, y: f32, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let length_squared = dx * dx + dy * dy;
    var t = 0.0;
    if (length_squared > 1.0e-12) {
        t = clamp(((x - a.x) * dx + (y - a.y) * dy) / length_squared, 0.0, 1.0);
    }
    let px = a.x + dx * t;
    let py = a.y + dy * t;
    let ex = x - px;
    let ey = y - py;
    let distance = sqrt(ex * ex + ey * ey);
    if (is_finite_f32(distance)) {
        return distance;
    }
    return pos_inf();
}

fn path_point_texel(index: u32) -> vec4<f32> {
    let dimensions = textureDimensions(tex_b);
    let width = i32(dimensions.x);
    let linear = i32(index);
    let px = linear % width;
    let py = linear / width;
    return textureLoad(tex_b, vec2<i32>(px, py), 0);
}

fn path_fill_coverage(x: f32, y: f32, segment_count: u32, fill_rule: u32) -> f32 {
    if (segment_count == 0u) {
        return 0.0;
    }
    var winding: i32 = 0;
    var nearest = pos_inf();
    for (var i: u32 = 0u; i < segment_count; i = i + 1u) {
        let segment = path_point_texel(i);
        let a = segment.xy;
        let b = segment.zw;
        let cross = (b.x - a.x) * (y - a.y) - (x - a.x) * (b.y - a.y);
        if (a.y <= y) {
            if (b.y > y && cross > 0.0) {
                winding = winding + 1;
            }
        } else {
            if (b.y <= y && cross < 0.0) {
                winding = winding - 1;
            }
        }
        let distance = point_segment_distance(x, y, a, b);
        if (distance < nearest) {
            nearest = distance;
        }
    }
    if (!is_finite_f32(nearest)) {
        return 0.0;
    }
    var inside = winding != 0;
    if (fill_rule == 1u) {
        inside = (winding % 2) != 0;
    }
    var signed_distance = nearest;
    if (inside) {
        signed_distance = -nearest;
    }
    return clamp(0.5 - signed_distance, 0.0, 1.0);
}

fn path_stroke_coverage(x: f32, y: f32, width: f32, segment_count: u32) -> f32 {
    if (!is_finite_f32(width) || !(width > 0.0) || segment_count == 0u) {
        return 0.0;
    }
    var nearest = pos_inf();
    for (var i: u32 = 0u; i < segment_count; i = i + 1u) {
        let segment = path_point_texel(i);
        let distance = point_segment_distance(x, y, segment.xy, segment.zw);
        if (distance < nearest) {
            nearest = distance;
        }
    }
    if (!is_finite_f32(nearest)) {
        return 0.0;
    }
    return clamp((width * 0.5 + 0.5) - nearest, 0.0, 1.0);
}

fn sample_gradient(t: f32, stop_count: u32) -> vec4<f32> {
    if (stop_count == 0u) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    let first_color = textureLoad(tex_c, vec2<i32>(0, 0), 0);
    if (stop_count == 1u) {
        return first_color;
    }
    let first_position = clamp(textureLoad(tex_c, vec2<i32>(0, 1), 0).x, 0.0, 1.0);
    if (t <= first_position) {
        return first_color;
    }
    for (var i: u32 = 0u; i + 1u < stop_count; i = i + 1u) {
        let left_color = textureLoad(tex_c, vec2<i32>(0, i32(2u * i)), 0);
        let left_position = clamp(textureLoad(tex_c, vec2<i32>(0, i32(2u * i + 1u)), 0).x, 0.0, 1.0);
        let right_color = textureLoad(tex_c, vec2<i32>(0, i32(2u * i + 2u)), 0);
        let right_position = clamp(textureLoad(tex_c, vec2<i32>(0, i32(2u * i + 3u)), 0).x, 0.0, 1.0);
        if (t > right_position) {
            continue;
        }
        if (right_position - left_position <= 1.0e-6) {
            return right_color;
        }
        let local = clamp((t - left_position) / (right_position - left_position), 0.0, 1.0);
        let alpha = left_color.a + (right_color.a - left_color.a) * local;
        if (!(alpha > 1.0e-6)) {
            return vec4<f32>(0.0, 0.0, 0.0, 0.0);
        }
        let red = (left_color.r * left_color.a * (1.0 - local) + right_color.r * right_color.a * local) / alpha;
        let green = (left_color.g * left_color.a * (1.0 - local) + right_color.g * right_color.a * local) / alpha;
        let blue = (left_color.b * left_color.a * (1.0 - local) + right_color.b * right_color.a * local) / alpha;
        return vec4<f32>(
            clamp(red, 0.0, 1.0),
            clamp(green, 0.0, 1.0),
            clamp(blue, 0.0, 1.0),
            clamp(alpha, 0.0, 1.0),
        );
    }
    return textureLoad(tex_c, vec2<i32>(0, i32(2u * (stop_count - 1u))), 0);
}

fn radial_radii(radial_shape: u32, bounds: vec4<f32>, center_x: f32, center_y: f32) -> vec2<f32> {
    let half_width = abs(bounds.z) * 0.5;
    let half_height = abs(bounds.w) * 0.5;
    let left = bounds.x;
    let right = bounds.x + bounds.z;
    let top = bounds.y;
    let bottom = bounds.y + bounds.w;
    var farthest_squared = 0.0;
    var ratio_squared = 0.0;
    var corners = array<vec2<f32>, 4>(
        vec2<f32>(left, top),
        vec2<f32>(right, top),
        vec2<f32>(right, bottom),
        vec2<f32>(left, bottom),
    );
    for (var i: u32 = 0u; i < 4u; i = i + 1u) {
        let corner = corners[i];
        let dx = corner.x - center_x;
        let dy = corner.y - center_y;
        farthest_squared = max(farthest_squared, dx * dx + dy * dy);
        if (half_width > 1.0e-6 && half_height > 1.0e-6) {
            let nx = dx / half_width;
            let ny = dy / half_height;
            ratio_squared = max(ratio_squared, nx * nx + ny * ny);
        }
    }
    if (radial_shape == 0u) {
        let radius = sqrt(farthest_squared);
        return vec2<f32>(radius, radius);
    }
    let scale = sqrt(ratio_squared);
    return vec2<f32>(scale * half_width, scale * half_height);
}

fn gradient_parameter(
    bounds: vec4<f32>,
    local: vec2<f32>,
    gradient_kind: u32,
    radial_shape: u32,
    angle_deg: f32,
    radial_center: vec2<f32>,
    valid: bool,
) -> f32 {
    if (!valid) {
        return 0.0;
    }
    if (gradient_kind == 0u) {
        let radians = angle_deg * 0.017453292519943295;
        let sin_angle = sin(radians);
        let cos_angle = cos(radians);
        let direction_x = sin_angle;
        let direction_y = -cos_angle;
        let length = abs(bounds.z) * abs(sin_angle) + abs(bounds.w) * abs(cos_angle);
        if (!(length > 1.0e-6)) {
            return 0.0;
        }
        let center_x = bounds.x + bounds.z * 0.5;
        let center_y = bounds.y + bounds.w * 0.5;
        let projection = (local.x - center_x) * direction_x + (local.y - center_y) * direction_y;
        let parameter = 0.5 + projection / length;
        if (is_finite_f32(parameter)) {
            return clamp(parameter, 0.0, 1.0);
        }
        return 0.0;
    }
    let center_x = bounds.x + radial_center.x;
    let center_y = bounds.y + radial_center.y;
    let radii = radial_radii(radial_shape, bounds, center_x, center_y);
    if (!(radii.x > 1.0e-6) || !(radii.y > 1.0e-6)) {
        return 0.0;
    }
    let normalized_x = (local.x - center_x) / radii.x;
    let normalized_y = (local.y - center_y) / radii.y;
    let parameter = sqrt(normalized_x * normalized_x + normalized_y * normalized_y);
    if (is_finite_f32(parameter)) {
        return clamp(parameter, 0.0, 1.0);
    }
    return 0.0;
}

fn sample_image_linear(bounds: vec4<f32>, local: vec2<f32>) -> vec4<f32> {
    let dims_tex = textureDimensions(tex_c);
    let width = i32(dims_tex.x);
    let height = i32(dims_tex.y);
    if (width <= 0 || height <= 0) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    let u_coord = (local.x - bounds.x) / bounds.z;
    let v_coord = (local.y - bounds.y) / bounds.w;
    let x = u_coord * f32(width) - 0.5;
    let y = v_coord * f32(height) - 0.5;
    let clamped_x = clamp(x, 0.0, f32(width - 1));
    let clamped_y = clamp(y, 0.0, f32(height - 1));
    let x0 = i32(floor(clamped_x));
    let y0 = i32(floor(clamped_y));
    let x1 = min(x0 + 1, width - 1);
    let y1 = min(y0 + 1, height - 1);
    let tx = clamped_x - f32(x0);
    let ty = clamped_y - f32(y0);
    let top_left = textureLoad(tex_c, vec2<i32>(x0, y0), 0);
    let top_right = textureLoad(tex_c, vec2<i32>(x1, y0), 0);
    let bottom_left = textureLoad(tex_c, vec2<i32>(x0, y1), 0);
    let bottom_right = textureLoad(tex_c, vec2<i32>(x1, y1), 0);
    let top = top_left * (1.0 - tx) + top_right * tx;
    let bottom = bottom_left * (1.0 - tx) + bottom_right * tx;
    return top * (1.0 - ty) + bottom * ty;
}

@fragment
fn fs_paint(frag: FragmentIn) -> @location(0) vec4<f32> {
    let local_pixel = vec2<i32>(frag.position.xy);
    let dst = textureLoad(tex_a, local_pixel, 0);
    let target_center = u.region.xy + frag.position.xy;
    if (u.flags_u2.y != 0u) {
        let clip = u.clip;
        if (target_center.x < clip.x
            || target_center.x > clip.x + clip.z
            || target_center.y < clip.y
            || target_center.y > clip.y + clip.w
        ) {
            return dst;
        }
    }
    let local = vec2<f32>(
        u.inv_m.x * target_center.x + u.inv_m.z * target_center.y + u.inv_t.x,
        u.inv_m.y * target_center.x + u.inv_m.w * target_center.y + u.inv_t.y,
    );
    let shape_kind = u.flags_u.x;
    let paint_kind = u.flags_u.y;
    let radius = u.params.x;
    let stroke = u.params.y;
    let opacity = u.params.z;
    var coverage = 0.0;
    if (shape_kind == 0u) {
        let half_size = u.bounds.zw * 0.5;
        let point = local - vec2<f32>(u.bounds.x, u.bounds.y) - half_size;
        let distance = rounded_box_distance(point, half_size, radius);
        coverage = coverage_from_distance(distance, stroke);
    } else if (shape_kind == 1u) {
        let half_size = u.bounds.zw * 0.5;
        let point = local - vec2<f32>(u.bounds.x, u.bounds.y) - half_size;
        let distance = ellipse_distance(point, half_size);
        coverage = coverage_from_distance(distance, stroke);
    } else if (shape_kind >= 2u) {
        let pixel_x = i32(floor(target_center.x));
        let pixel_y = i32(floor(target_center.y));
        if (pixel_x < i32(u.source_region.x)
            || pixel_x >= i32(u.source_region.z)
            || pixel_y < i32(u.source_region.y)
            || pixel_y >= i32(u.source_region.w)
        ) {
            return dst;
        }
        if (shape_kind == 2u) {
            coverage = path_fill_coverage(local.x, local.y, u.flags_u3.x, u.flags_u2.z);
        } else {
            coverage = path_stroke_coverage(local.x, local.y, stroke, u.flags_u3.x);
        }
    }
    if (u.flags_u4.y != 0u) {
        let half_size = u.local_clip.zw * 0.5;
        let point = local - vec2<f32>(u.local_clip.x, u.local_clip.y) - half_size;
        let distance = rounded_box_radii_distance(point, half_size, u.local_clip_radii);
        let clip_coverage = coverage_from_distance(distance, 0.0);
        coverage = min(coverage, clip_coverage);
    }
    if (!(coverage > 0.0)) {
        return dst;
    }
    var src = vec4<f32>(u.color.r, u.color.g, u.color.b, u.color.a);
    if (paint_kind == 1u) {
        let parameter = gradient_parameter(
            u.bounds,
            local,
            u.flags_u.z,
            u.flags_u.w,
            u.params.w,
            vec2<f32>(u.gradient.x, u.gradient.y),
            u.flags_u4.x != 0u,
        );
        src = sample_gradient(parameter, u.flags_u2.w);
    } else if (paint_kind == 2u) {
        src = sample_image_linear(u.bounds, local);
    }
    let alpha = clamp(src.a * opacity * coverage, 0.0, 1.0);
    if (!(alpha > 0.0)) {
        return dst;
    }
    let painted = vec4<f32>(src.r, src.g, src.b, alpha);
    return composite(dst, painted, u.flags_u2.x);
}

@fragment
fn fs_composite(frag: FragmentIn) -> @location(0) vec4<f32> {
    let local_pixel = vec2<i32>(frag.position.xy);
    let dst = textureLoad(tex_a, local_pixel, 0);
    let target_x = i32(u.target_region.x) + local_pixel.x;
    let target_y = i32(u.target_region.y) + local_pixel.y;
    let tail = u.flags_u4.x != 0u;
    var inside = false;
    if (tail) {
        inside = target_x >= i32(u.support.x) && target_y >= i32(u.support.y);
    } else {
        let source_left = i32(u.source_region.x);
        let source_top = i32(u.source_region.y);
        let source_right = i32(u.source_region.x + u.source_region.z);
        let source_bottom = i32(u.source_region.y + u.source_region.w);
        inside = target_x >= source_left
            && target_x < source_right
            && target_y >= source_top
            && target_y < source_bottom;
    }
    if (!inside) {
        return dst;
    }
    let center_x = f32(target_x) + 0.5;
    let center_y = f32(target_y) + 0.5;
    if (u.flags_u2.y != 0u) {
        let clip = u.clip;
        if (center_x < clip.x
            || center_x > clip.x + clip.z
            || center_y < clip.y
            || center_y > clip.y + clip.w
        ) {
            return dst;
        }
    }
    var sample_x = target_x;
    var sample_y = target_y;
    if (tail) {
        sample_x = min(sample_x, i32(u.source_region.x + u.source_region.z) - 1);
        sample_y = min(sample_y, i32(u.source_region.y + u.source_region.w) - 1);
    }
    let source_local = vec2<i32>(
        sample_x - i32(u.source_region.x),
        sample_y - i32(u.source_region.y),
    );
    let src = textureLoad(tex_b, source_local, 0);
    if (!(src.a > 0.0)) {
        return dst;
    }
    let alpha = clamp(src.a * u.params.x, 0.0, 1.0);
    if (!(alpha > 0.0)) {
        return dst;
    }
    return composite(
        dst,
        vec4<f32>(src.r, src.g, src.b, alpha),
        u.flags_u2.x,
    );
}

@fragment
fn fs_premultiply(frag: FragmentIn) -> @location(0) vec4<f32> {
    let pixel = textureLoad(tex_a, vec2<i32>(frag.position.xy), 0);
    let alpha = clamp(pixel.a, 0.0, 1.0);
    return vec4<f32>(pixel.r * alpha, pixel.g * alpha, pixel.b * alpha, alpha);
}

@fragment
fn fs_blur_h(frag: FragmentIn) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(frag.position.xy);
    let dimensions = textureDimensions(tex_a);
    let width = i32(dimensions.x);
    let radius = i32(u.flags_u4.x);
    var sum = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    for (var dx: i32 = -radius; dx <= radius; dx = dx + 1) {
        let sx = clamp(pixel.x + dx, 0, width - 1);
        sum = sum + textureLoad(tex_a, vec2<i32>(sx, pixel.y), 0);
    }
    return sum / f32(2 * radius + 1);
}

@fragment
fn fs_blur_v(frag: FragmentIn) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(frag.position.xy);
    let dimensions = textureDimensions(tex_a);
    let height = i32(dimensions.y);
    let radius = i32(u.flags_u4.x);
    var sum = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    for (var dy: i32 = -radius; dy <= radius; dy = dy + 1) {
        let sy = clamp(pixel.y + dy, 0, height - 1);
        sum = sum + textureLoad(tex_a, vec2<i32>(pixel.x, sy), 0);
    }
    return sum / f32(2 * radius + 1);
}

@fragment
fn fs_unpremultiply(frag: FragmentIn) -> @location(0) vec4<f32> {
    let pixel = textureLoad(tex_a, vec2<i32>(frag.position.xy), 0);
    let alpha = clamp(pixel.a, 0.0, 1.0);
    if (alpha <= 1.0e-5) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    return vec4<f32>(
        clamp(pixel.r / alpha, 0.0, 1.0),
        clamp(pixel.g / alpha, 0.0, 1.0),
        clamp(pixel.b / alpha, 0.0, 1.0),
        alpha,
    );
}

@fragment
fn fs_extract_alpha(frag: FragmentIn) -> @location(0) vec4<f32> {
    let pixel = textureLoad(tex_a, vec2<i32>(frag.position.xy), 0);
    let alpha = clamp(pixel.a, 0.0, 1.0);
    return vec4<f32>(alpha, alpha, alpha, alpha);
}

@fragment
fn fs_color_adjust(frag: FragmentIn) -> @location(0) vec4<f32> {
    let pixel = textureLoad(tex_a, vec2<i32>(frag.position.xy), 0);
    let brightness = u.flags_f.x;
    let contrast = u.flags_f.y;
    let saturation = u.flags_f.z;
    let red = (pixel.r * brightness - 0.5) * contrast + 0.5;
    let green = (pixel.g * brightness - 0.5) * contrast + 0.5;
    let blue = (pixel.b * brightness - 0.5) * contrast + 0.5;
    let luma = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
    return vec4<f32>(
        clamp(luma + (red - luma) * saturation, 0.0, 1.0),
        clamp(luma + (green - luma) * saturation, 0.0, 1.0),
        clamp(luma + (blue - luma) * saturation, 0.0, 1.0),
        clamp(pixel.a, 0.0, 1.0),
    );
}

@fragment
fn fs_glow(frag: FragmentIn) -> @location(0) vec4<f32> {
    let local_pixel = vec2<i32>(frag.position.xy);
    let content = textureLoad(tex_a, local_pixel, 0);
    let mask = clamp(textureLoad(tex_b, local_pixel, 0).x, 0.0, 1.0);
    let halo_alpha = clamp(mask * u.color.a * u.flags_f.x, 0.0, 1.0);
    let glow = vec4<f32>(u.color.r, u.color.g, u.color.b, halo_alpha);
    return composite(glow, content, 0u);
}

@fragment
fn fs_shadow(frag: FragmentIn) -> @location(0) vec4<f32> {
    let local_pixel = vec2<i32>(frag.position.xy);
    let region_x = i32(u.region.x);
    let region_y = i32(u.region.y);
    let region_width = i32(u.region.z);
    let region_height = i32(u.region.w);
    let target_width = i32(u.target_info.x);
    let target_height = i32(u.target_info.y);
    let offset_x = i32(u.target_info.z);
    let offset_y = i32(u.target_info.w);
    let global_x = region_x + local_pixel.x - offset_x;
    let global_y = region_y + local_pixel.y - offset_y;
    var mask = 0.0;
    if (global_x >= 0 && global_x < target_width && global_y >= 0 && global_y < target_height) {
        let source_x = global_x - region_x;
        let source_y = global_y - region_y;
        if (source_x >= 0 && source_y >= 0) {
            let clamped_x = min(source_x, region_width - 1);
            let clamped_y = min(source_y, region_height - 1);
            mask = textureLoad(tex_b, vec2<i32>(clamped_x, clamped_y), 0).x;
        }
    }
    let content = textureLoad(tex_a, local_pixel, 0);
    let shadow = vec4<f32>(u.color.r, u.color.g, u.color.b, clamp(mask * u.color.a, 0.0, 1.0));
    return composite(shadow, content, 0u);
}

fn mask_distance_coverage(distance: f32, feather: f32) -> f32 {
    if (!is_finite_f32(distance)) {
        if (distance < 0.0) {
            return 1.0;
        }
        return 0.0;
    }
    if (is_finite_f32(feather) && feather > 0.0) {
        return clamp(0.5 - distance / feather, 0.0, 1.0);
    }
    return clamp(0.5 - distance, 0.0, 1.0);
}

fn mask_rounded_distance(
    local: vec2<f32>,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
) -> f32 {
    let half_width = width * 0.5;
    let half_height = height * 0.5;
    if (!(half_width > 0.0) || !(half_height > 0.0)) {
        return pos_inf();
    }
    let center_x = x + half_width;
    let center_y = y + half_height;
    let clamped_radius = clamp(radius, 0.0, min(half_width, half_height));
    let qx = abs(local.x - center_x) - (half_width - clamped_radius);
    let qy = abs(local.y - center_y) - (half_height - clamped_radius);
    let outside_x = max(qx, 0.0);
    let outside_y = max(qy, 0.0);
    return sqrt(outside_x * outside_x + outside_y * outside_y)
        + min(max(qx, qy), 0.0)
        - clamped_radius;
}

fn mask_ellipse_distance(
    local: vec2<f32>,
    center_x: f32,
    center_y: f32,
    radius_x: f32,
    radius_y: f32,
) -> f32 {
    if (!(radius_x > 0.0) || !(radius_y > 0.0)) {
        return pos_inf();
    }
    let dx = local.x - center_x;
    let dy = local.y - center_y;
    let nx = dx / radius_x;
    let ny = dy / radius_y;
    let implicit = nx * nx + ny * ny - 1.0;
    let gx = 2.0 * dx / (radius_x * radius_x);
    let gy = 2.0 * dy / (radius_y * radius_y);
    let gradient = length(vec2<f32>(gx, gy));
    if (gradient > 1.0e-6) {
        return implicit / gradient;
    }
    if (implicit < 0.0) {
        return -1.0;
    }
    return 1.0;
}

fn mask_data_texel(index: u32) -> vec4<f32> {
    let dimensions = textureDimensions(tex_b);
    let width = i32(dimensions.x);
    let linear = i32(index);
    return textureLoad(tex_b, vec2<i32>(linear % width, linear / width), 0);
}

fn mask_polygon_coverage(
    start: u32,
    count: u32,
    x: f32,
    y: f32,
    feather: f32,
) -> f32 {
    if (count < 3u) {
        return 0.0;
    }
    var winding: i32 = 0;
    var nearest = pos_inf();
    for (var i: u32 = 0u; i < count; i = i + 1u) {
        let next = (i + 1u) % count;
        let a = mask_data_texel(start + i).xy;
        let b = mask_data_texel(start + next).xy;
        let cross = (b.x - a.x) * (y - a.y) - (x - a.x) * (b.y - a.y);
        if (a.y <= y) {
            if (b.y > y && cross > 0.0) {
                winding = winding + 1;
            }
        } else {
            if (b.y <= y && cross < 0.0) {
                winding = winding - 1;
            }
        }
        let distance = point_segment_distance(x, y, a, b);
        if (distance < nearest) {
            nearest = distance;
        }
    }
    if (!is_finite_f32(nearest)) {
        return 0.0;
    }
    var signed_distance = nearest;
    if (winding != 0) {
        signed_distance = -nearest;
    }
    return mask_distance_coverage(signed_distance, feather);
}

fn mask_shape_coverage(
    kind: u32,
    local: vec2<f32>,
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    feather: f32,
) -> f32 {
    if (!is_finite_f32(local.x) || !is_finite_f32(local.y)) {
        return 0.0;
    }
    if (kind == 0u) {
        let distance = mask_rounded_distance(local, a, b, c, d, e);
        return mask_distance_coverage(distance, feather);
    }
    if (kind == 1u) {
        let distance = mask_ellipse_distance(local, a, b, c, d);
        return mask_distance_coverage(distance, feather);
    }
    return mask_polygon_coverage(u32(a), u32(b), local.x, local.y, feather);
}

fn single_mask_coverage(mask_index: u32, center: vec2<f32>) -> f32 {
    let base = mask_index * 5u;
    let v0 = mask_data_texel(base);
    let v1 = mask_data_texel(base + 1u);
    let v2 = mask_data_texel(base + 2u);
    let v3 = mask_data_texel(base + 3u);
    let v4 = mask_data_texel(base + 4u);
    if (!(v4.x > 0.5)) {
        return 0.0;
    }
    let local = vec2<f32>(
        v0.x * center.x + v0.z * center.y + v1.x,
        v0.y * center.x + v0.w * center.y + v1.y,
    );
    let raw = mask_shape_coverage(
        u32(v2.x + 0.5),
        local,
        v2.y,
        v2.z,
        v2.w,
        v3.x,
        v3.y,
        v1.z,
    );
    var inverted = raw;
    if (v3.w > 0.5) {
        inverted = 1.0 - raw;
    }
    return clamp(inverted * v1.w, 0.0, 1.0);
}

@fragment
fn fs_mask(frag: FragmentIn) -> @location(0) vec4<f32> {
    let local_pixel = vec2<i32>(frag.position.xy);
    let pixel = textureLoad(tex_a, local_pixel, 0);
    let center = u.region.xy + frag.position.xy;
    let mask_count = u.flags_u4.x;
    var combined = 0.0;
    var initialized = false;
    for (var i: u32 = 0u; i < mask_count; i = i + 1u) {
        let alpha = single_mask_coverage(i, center);
        if (!initialized) {
            combined = alpha;
            initialized = true;
        } else {
            let mode = u32(mask_data_texel(i * 5u + 3u).z + 0.5);
            if (mode == 0u) {
                combined = combined + alpha * (1.0 - combined);
            } else if (mode == 1u) {
                combined = combined * (1.0 - alpha);
            } else {
                combined = combined * alpha;
            }
        }
        combined = clamp(combined, 0.0, 1.0);
    }
    if (!initialized) {
        combined = 1.0;
    }
    if (!(combined > 0.0)) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    if (combined < 1.0) {
        let alpha = clamp(pixel.a * combined, 0.0, 1.0);
        if (!(alpha > 0.0)) {
            return vec4<f32>(0.0, 0.0, 0.0, 0.0);
        }
        return vec4<f32>(pixel.r, pixel.g, pixel.b, alpha);
    }
    return pixel;
}

@fragment
fn fs_matte(frag: FragmentIn) -> @location(0) vec4<f32> {
    let local_pixel = vec2<i32>(frag.position.xy);
    let pixel = textureLoad(tex_a, local_pixel, 0);
    let matte = textureLoad(tex_b, local_pixel, 0);
    let matte_alpha = clamp(matte.a, 0.0, 1.0);
    let mode = u.flags_u.x;
    var coverage = matte_alpha;
    if (mode == 1u || mode == 3u) {
        let luma = 0.2126 * matte.r + 0.7152 * matte.g + 0.0722 * matte.b;
        coverage = clamp(luma, 0.0, 1.0) * matte_alpha;
    }
    if (mode == 2u || mode == 3u) {
        coverage = 1.0 - coverage;
    }
    coverage = clamp(coverage, 0.0, 1.0);
    if (!(coverage > 0.0)) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    if (coverage < 1.0) {
        let alpha = clamp(pixel.a * coverage, 0.0, 1.0);
        if (!(alpha > 0.0)) {
            return vec4<f32>(0.0, 0.0, 0.0, 0.0);
        }
        return vec4<f32>(pixel.r, pixel.g, pixel.b, alpha);
    }
    return pixel;
}

@fragment
fn fs_final(frag: FragmentIn) -> @location(0) vec4<f32> {
    let pixel = textureLoad(tex_a, vec2<i32>(frag.position.xy), 0);
    return vec4<f32>(
        clamp(pixel.r, 0.0, 1.0),
        clamp(pixel.g, 0.0, 1.0),
        clamp(pixel.b, 0.0, 1.0),
        clamp(pixel.a, 0.0, 1.0),
    );
}
