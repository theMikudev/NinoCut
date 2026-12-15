struct Layer {
    rect: vec4<f32>,
    color: vec4<f32>,
    viewport: vec2<f32>,
    radius: f32,
    opacity: f32,
    matrix: vec4<f32>,
    translation: vec2<f32>,
    shape: u32,
    stroke: f32,
};

@group(0) @binding(0) var<uniform> layer: Layer;
@group(0) @binding(1) var layer_texture: texture_2d<f32>;
@group(0) @binding(2) var layer_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) local: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOutput {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
    );
    let corner = corners[index];
    let local = layer.rect.xy + corner * layer.rect.zw;
    let transformed = vec2<f32>(
        layer.matrix.x * local.x + layer.matrix.z * local.y,
        layer.matrix.y * local.x + layer.matrix.w * local.y,
    ) + layer.translation;
    let ndc = vec2<f32>(
        (transformed.x / layer.viewport.x) * 2.0 - 1.0,
        1.0 - (transformed.y / layer.viewport.y) * 2.0,
    );

    var output: VertexOutput;
    output.position = vec4<f32>(ndc, 0.0, 1.0);
    output.local = local;
    return output;
}

fn rounded_box_distance(point: vec2<f32>, half_size: vec2<f32>, radius: f32) -> f32 {
    let q = abs(point) - half_size + vec2<f32>(radius, radius);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

// First-order signed distance of the ellipse inscribed in half_size:
// f / |grad f| with f = (x / rx)^2 + (y / ry)^2 - 1. Matches the CPU
// reference rasterizer.
fn ellipse_distance(point: vec2<f32>, half_size: vec2<f32>) -> f32 {
    let rx2 = half_size.x * half_size.x;
    let ry2 = half_size.y * half_size.y;
    let implicit = (point.x * point.x) / rx2 + (point.y * point.y) / ry2 - 1.0;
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

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let size = layer.rect.zw;
    let half_size = size * 0.5;
    let point = input.local - layer.rect.xy - half_size;

    var distance: f32;
    if (layer.shape == 1u) {
        distance = ellipse_distance(point, half_size);
    } else {
        let radius = clamp(layer.radius, 0.0, min(half_size.x, half_size.y));
        distance = rounded_box_distance(point, half_size, radius);
    }

    var coverage = clamp(0.5 - distance, 0.0, 1.0);
    if (layer.stroke > 0.0) {
        let inner = clamp(0.5 - distance - layer.stroke, 0.0, 1.0);
        coverage = max(coverage - inner, 0.0);
    }

    let uv = (input.local - layer.rect.xy) / size;
    let sampled = textureSample(layer_texture, layer_sampler, uv);
    let alpha = layer.color.a * sampled.a * layer.opacity * coverage;
    return vec4<f32>(layer.color.rgb * sampled.rgb, alpha);
}
