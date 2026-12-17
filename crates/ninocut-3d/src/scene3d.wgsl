// Forward renderer for imported glTF scenes drawn to an offscreen linear
// Rgba16Float target with a Depth32Float depth buffer. The CPU side bakes world
// transforms and linear-blend skinning into the vertex positions and normals,
// so this shader only applies the camera view-projection. Shading mirrors the
// CPU reference model in render/shading.rs: metallic-roughness factors, base
// color / metallic-roughness / normal / occlusion / emissive textures, a
// Blinn-Phong specular approximation, and directional, point, and spot lights.
//
// Textures are sampled manually with textureLoad so wrapping, nearest/linear
// filtering, sRGB decode, and texel edge handling match DecodedImage::sample
// on the CPU reference instead of relying on driver sampler behavior.

const MAX_LIGHTS: u32 = 8u;
const EPSILON: f32 = 1.1920929e-7;
const F32_MAX: f32 = 3.402823466e38;

struct GpuLight {
    // xyz: world position for point/spot lights; w: kind (0 directional,
    // 1 point, 2 spot).
    position: vec4<f32>,
    // xyz: unit direction toward the light for directional lights, or the
    // spot axis direction (the negated light travel direction) for spot lights.
    direction: vec4<f32>,
    // rgb: linear light color.
    color: vec4<f32>,
    // x: intensity, y: range (<= 0 for none), z: inner cone cosine,
    // w: outer cone cosine.
    params: vec4<f32>,
};

struct SceneUniform {
    view_projection: mat4x4<f32>,
    eye_position: vec4<f32>,
    ambient: vec4<f32>,
    light_count: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
    lights: array<GpuLight, 8>,
};

struct MaterialUniform {
    base_color: vec4<f32>,
    // xyz: emissive factor, w: metallic factor.
    emissive_metallic: vec4<f32>,
    // x: roughness, y: alpha cutoff, z: normal scale, w: occlusion strength.
    roughness_alpha: vec4<f32>,
    // x: alpha mode (0 opaque, 1 mask, 2 blend), y: texture presence bits.
    flags: vec4<u32>,
    // x: wrap_s (0 clamp, 1 repeat, 2 mirror), y: wrap_t, z: mag filter
    // (0 nearest, 1 linear), w: reserved.
    base_params: vec4<u32>,
    mr_params: vec4<u32>,
    normal_params: vec4<u32>,
    occlusion_params: vec4<u32>,
    emissive_params: vec4<u32>,
};

@group(0) @binding(0) var<uniform> scene: SceneUniform;
@group(1) @binding(0) var<uniform> material: MaterialUniform;
@group(1) @binding(1) var base_color_texture: texture_2d<f32>;
@group(1) @binding(2) var metallic_roughness_texture: texture_2d<f32>;
@group(1) @binding(3) var normal_texture: texture_2d<f32>;
@group(1) @binding(4) var occlusion_texture: texture_2d<f32>;
@group(1) @binding(5) var emissive_texture: texture_2d<f32>;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec3<f32>,
    @location(3) bitangent: vec3<f32>,
    @location(4) uv: vec2<f32>,
    @location(5) uv_normal: vec2<f32>,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec3<f32>,
    @location(3) bitangent: vec3<f32>,
    @location(4) uv: vec2<f32>,
    @location(5) uv_normal: vec2<f32>,
};

struct SamplePlan {
    c00: vec2<i32>,
    c10: vec2<i32>,
    c01: vec2<i32>,
    c11: vec2<i32>,
    fx: f32,
    fy: f32,
    linear: u32,
};

fn is_finite_f32(value: f32) -> bool {
    return (value == value) && (abs(value) <= F32_MAX);
}

fn normalize_or(value: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let len = length(value);
    if (len > EPSILON && len <= F32_MAX) {
        return value / len;
    }
    return fallback;
}

fn srgb_to_linear_channel(value: f32) -> f32 {
    if (value <= 0.04045) {
        return value / 12.92;
    }
    return pow((value + 0.055) / 1.055, 2.4);
}

fn decode_srgb(texel: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(
        srgb_to_linear_channel(texel.r),
        srgb_to_linear_channel(texel.g),
        srgb_to_linear_channel(texel.b),
        texel.a,
    );
}

fn wrap_coord(value: f32, mode: u32) -> f32 {
    var v = value;
    if (!is_finite_f32(v)) {
        v = 0.0;
    }
    if (mode == 0u) {
        return clamp(v, 0.0, 1.0);
    }
    if (mode == 1u) {
        return v - floor(v);
    }
    var repeat = v - floor(v * 0.5) * 2.0;
    if (repeat > 1.0) {
        repeat = 2.0 - repeat;
    } else {
        repeat = max(repeat, 0.0);
    }
    return repeat;
}

fn wrap_texel(coord: i32, size: i32) -> i32 {
    let m = coord % size;
    if (m < 0) {
        return m + size;
    }
    return m;
}

fn plan_sample(
    uv: vec2<f32>,
    size: vec2<f32>,
    wrap_s: u32,
    wrap_t: u32,
    mag_filter: u32,
) -> SamplePlan {
    let u = wrap_coord(uv.x, wrap_s);
    let v = wrap_coord(uv.y, wrap_t);
    let width = max(i32(size.x), 1);
    let height = max(i32(size.y), 1);
    var plan: SamplePlan;
    if (mag_filter == 0u) {
        let x = i32(floor(u * size.x));
        let y = i32(floor(v * size.y));
        let c = vec2<i32>(wrap_texel(x, width), wrap_texel(y, height));
        plan.c00 = c;
        plan.c10 = c;
        plan.c01 = c;
        plan.c11 = c;
        plan.fx = 0.0;
        plan.fy = 0.0;
        plan.linear = 0u;
        return plan;
    }
    let x = u * size.x - 0.5;
    let y = v * size.y - 0.5;
    let x0f = floor(x);
    let y0f = floor(y);
    let fx = x - x0f;
    let fy = y - y0f;
    let x0 = i32(x0f);
    let y0 = i32(y0f);
    let xa = wrap_texel(x0, width);
    let xb = wrap_texel(x0 + 1, width);
    let ya = wrap_texel(y0, height);
    let yb = wrap_texel(y0 + 1, height);
    plan.c00 = vec2<i32>(xa, ya);
    plan.c10 = vec2<i32>(xb, ya);
    plan.c01 = vec2<i32>(xa, yb);
    plan.c11 = vec2<i32>(xb, yb);
    plan.fx = fx;
    plan.fy = fy;
    plan.linear = 1u;
    return plan;
}

fn resolve_texels(
    t00: vec4<f32>,
    t10: vec4<f32>,
    t01: vec4<f32>,
    t11: vec4<f32>,
    plan: SamplePlan,
) -> vec4<f32> {
    if (plan.linear == 0u) {
        return t00;
    }
    let top = t00 + (t10 - t00) * plan.fx;
    let bottom = t01 + (t11 - t01) * plan.fx;
    return top + (bottom - top) * plan.fy;
}

fn orthonormal_tangent(raw_tangent: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    let t = raw_tangent - normal * dot(normal, raw_tangent);
    if (length(t) <= 1.0e-8) {
        var helper = vec3<f32>(0.0, 1.0, 0.0);
        if (abs(normal.x) < 0.9) {
            helper = vec3<f32>(1.0, 0.0, 0.0);
        }
        return normalize_or(cross(helper, normal), vec3<f32>(1.0, 0.0, 0.0));
    }
    return normalize_or(t, vec3<f32>(1.0, 0.0, 0.0));
}

fn point_attenuation(distance: f32, range: f32) -> f32 {
    if (!is_finite_f32(distance)) {
        return 0.0;
    }
    let squared = max(distance * distance, 1.0e-4);
    var attenuation = 1.0 / squared;
    if (range > 0.0 && range <= F32_MAX) {
        let ratio = clamp(distance / range, 0.0, 1.0);
        let cutoff = max(1.0 - ratio * ratio * ratio * ratio, 0.0);
        attenuation = attenuation * cutoff * cutoff;
    }
    return attenuation;
}

fn spot_attenuation(cos_angle: f32, inner_cos: f32, outer_cos: f32) -> f32 {
    if (!is_finite_f32(cos_angle)) {
        return 0.0;
    }
    let span = inner_cos - outer_cos;
    if (abs(span) <= 1.0e-6) {
        if (cos_angle >= outer_cos) {
            return 1.0;
        }
        return 0.0;
    }
    return clamp((cos_angle - outer_cos) / span, 0.0, 1.0);
}

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    var output: VertexOutput;
    output.clip_position = scene.view_projection * vec4<f32>(input.position, 1.0);
    output.world_position = input.position;
    output.normal = input.normal;
    output.tangent = input.tangent;
    output.bitangent = input.bitangent;
    output.uv = input.uv;
    output.uv_normal = input.uv_normal;
    return output;
}

@fragment
fn fs_main(
    input: VertexOutput,
    @builtin(front_facing) front_facing: bool,
) -> @location(0) vec4<f32> {
    let alpha_mode = material.flags.x;
    let texture_flags = material.flags.y;
    let uv = input.uv;

    var base_rgb = material.base_color.rgb;
    var alpha = material.base_color.a;
    if ((texture_flags & 1u) != 0u) {
        let dims = textureDimensions(base_color_texture);
        let plan = plan_sample(
            uv,
            vec2<f32>(f32(dims.x), f32(dims.y)),
            material.base_params.x,
            material.base_params.y,
            material.base_params.z,
        );
        let t00 = decode_srgb(textureLoad(base_color_texture, plan.c00, 0));
        let t10 = decode_srgb(textureLoad(base_color_texture, plan.c10, 0));
        let t01 = decode_srgb(textureLoad(base_color_texture, plan.c01, 0));
        let t11 = decode_srgb(textureLoad(base_color_texture, plan.c11, 0));
        let texel = resolve_texels(t00, t10, t01, t11, plan);
        base_rgb = base_rgb * texel.rgb;
        alpha = alpha * texel.a;
    }

    var metallic = material.emissive_metallic.w;
    var roughness = material.roughness_alpha.x;
    if ((texture_flags & 2u) != 0u) {
        let dims = textureDimensions(metallic_roughness_texture);
        let plan = plan_sample(
            uv,
            vec2<f32>(f32(dims.x), f32(dims.y)),
            material.mr_params.x,
            material.mr_params.y,
            material.mr_params.z,
        );
        let t00 = textureLoad(metallic_roughness_texture, plan.c00, 0);
        let t10 = textureLoad(metallic_roughness_texture, plan.c10, 0);
        let t01 = textureLoad(metallic_roughness_texture, plan.c01, 0);
        let t11 = textureLoad(metallic_roughness_texture, plan.c11, 0);
        let texel = resolve_texels(t00, t10, t01, t11, plan);
        roughness = clamp(roughness * clamp(texel.g, 0.0, 1.0), 0.0, 1.0);
        metallic = clamp(metallic * clamp(texel.b, 0.0, 1.0), 0.0, 1.0);
    }

    var emissive = material.emissive_metallic.rgb;
    if ((texture_flags & 16u) != 0u) {
        let dims = textureDimensions(emissive_texture);
        let plan = plan_sample(
            uv,
            vec2<f32>(f32(dims.x), f32(dims.y)),
            material.emissive_params.x,
            material.emissive_params.y,
            material.emissive_params.z,
        );
        let t00 = decode_srgb(textureLoad(emissive_texture, plan.c00, 0));
        let t10 = decode_srgb(textureLoad(emissive_texture, plan.c10, 0));
        let t01 = decode_srgb(textureLoad(emissive_texture, plan.c01, 0));
        let t11 = decode_srgb(textureLoad(emissive_texture, plan.c11, 0));
        let texel = resolve_texels(t00, t10, t01, t11, plan);
        emissive = emissive * texel.rgb;
    }

    var occlusion = 1.0;
    if ((texture_flags & 8u) != 0u) {
        let dims = textureDimensions(occlusion_texture);
        let plan = plan_sample(
            uv,
            vec2<f32>(f32(dims.x), f32(dims.y)),
            material.occlusion_params.x,
            material.occlusion_params.y,
            material.occlusion_params.z,
        );
        let t00 = textureLoad(occlusion_texture, plan.c00, 0);
        let t10 = textureLoad(occlusion_texture, plan.c10, 0);
        let t01 = textureLoad(occlusion_texture, plan.c01, 0);
        let t11 = textureLoad(occlusion_texture, plan.c11, 0);
        let texel = resolve_texels(t00, t10, t01, t11, plan);
        let strength = clamp(material.roughness_alpha.w, 0.0, 1.0);
        occlusion = 1.0 + strength * (clamp(texel.r, 0.0, 1.0) - 1.0);
    }

    var raw_normal = input.normal;
    if (!front_facing) {
        raw_normal = -raw_normal;
    }
    let geometric_normal = normalize_or(raw_normal, vec3<f32>(0.0, 0.0, 1.0));
    var shading_normal = geometric_normal;
    if ((texture_flags & 4u) != 0u) {
        let dims = textureDimensions(normal_texture);
        let plan = plan_sample(
            input.uv_normal,
            vec2<f32>(f32(dims.x), f32(dims.y)),
            material.normal_params.x,
            material.normal_params.y,
            material.normal_params.z,
        );
        let t00 = textureLoad(normal_texture, plan.c00, 0);
        let t10 = textureLoad(normal_texture, plan.c10, 0);
        let t01 = textureLoad(normal_texture, plan.c01, 0);
        let t11 = textureLoad(normal_texture, plan.c11, 0);
        let texel = resolve_texels(t00, t10, t01, t11, plan);
        let scale = material.roughness_alpha.z;
        let n = normalize_or(geometric_normal, vec3<f32>(0.0, 0.0, 1.0));
        let frame_tangent = orthonormal_tangent(input.tangent, n);
        var handedness = 1.0;
        if (dot(cross(n, frame_tangent), input.bitangent) < 0.0) {
            handedness = -1.0;
        }
        let frame_bitangent = cross(n, frame_tangent) * handedness;
        let mapped = frame_tangent * ((texel.r * 2.0 - 1.0) * scale)
            + frame_bitangent * ((texel.g * 2.0 - 1.0) * scale)
            + n * (texel.b * 2.0 - 1.0);
        shading_normal = normalize_or(mapped, n);
    }

    let view = normalize_or(
        scene.eye_position.xyz - input.world_position,
        vec3<f32>(0.0, 0.0, 1.0),
    );
    let specular_color = vec3<f32>(
        0.04 + (base_rgb.r - 0.04) * metallic,
        0.04 + (base_rgb.g - 0.04) * metallic,
        0.04 + (base_rgb.b - 0.04) * metallic,
    );
    let shininess = clamp(2.0 / (roughness * roughness + 1.0e-4) - 2.0, 1.0, 4096.0);
    let roughness_rem = max(1.0 - roughness, 0.0);
    let specular_strength = roughness_rem * roughness_rem;

    var diffuse_irradiance = scene.ambient.rgb * occlusion;
    var specular = vec3<f32>(0.0, 0.0, 0.0);

    let light_count = min(scene.light_count, MAX_LIGHTS);
    for (var index = 0u; index < light_count; index = index + 1u) {
        let light = scene.lights[index];
        let intensity = light.params.x;
        if (intensity <= 0.0) {
            continue;
        }
        let kind = light.position.w;
        var to_light = vec3<f32>(0.0, 0.0, 0.0);
        var attenuation = 1.0;
        if (kind < 0.5) {
            to_light = normalize_or(light.direction.xyz, vec3<f32>(0.0, 0.0, 0.0));
            if (length(to_light) <= 1.0e-8) {
                continue;
            }
        } else if (kind < 1.5) {
            let offset = light.position.xyz - input.world_position;
            let distance = length(offset);
            let direction = normalize_or(offset, vec3<f32>(0.0, 0.0, 0.0));
            if (length(direction) <= 1.0e-8) {
                continue;
            }
            to_light = direction;
            attenuation = point_attenuation(distance, light.params.y);
        } else {
            let offset = light.position.xyz - input.world_position;
            let distance = length(offset);
            let direction = normalize_or(offset, vec3<f32>(0.0, 0.0, 0.0));
            if (length(direction) <= 1.0e-8) {
                continue;
            }
            to_light = direction;
            let axis = normalize_or(light.direction.xyz, vec3<f32>(0.0, 0.0, 0.0));
            let cos_angle = dot(axis, to_light);
            let cone = spot_attenuation(cos_angle, light.params.z, light.params.w);
            if (cone <= 0.0) {
                continue;
            }
            attenuation = point_attenuation(distance, light.params.y) * cone;
        }
        if (attenuation <= 0.0) {
            continue;
        }
        let color = light.color.rgb;
        let n_dot_l = max(dot(shading_normal, to_light), 0.0);
        if (n_dot_l > 0.0) {
            let irradiance = n_dot_l * intensity * attenuation;
            diffuse_irradiance = diffuse_irradiance + color * irradiance;
            let halfway = normalize_or(to_light + view, to_light);
            let n_dot_h = max(dot(shading_normal, halfway), 0.0);
            let specular_term = pow(n_dot_h, shininess) * specular_strength * irradiance;
            specular = specular + specular_color * color * specular_term;
        }
    }

    let diffuse_scale = 1.0 - metallic;
    let color = base_rgb * diffuse_scale * diffuse_irradiance + specular + emissive;
    var output_alpha = clamp(alpha, 0.0, 1.0);
    if (alpha_mode == 0u) {
        output_alpha = 1.0;
    } else if (alpha_mode == 1u) {
        if (output_alpha < material.roughness_alpha.y) {
            discard;
        }
        output_alpha = 1.0;
    } else {
        if (output_alpha <= 0.0) {
            discard;
        }
    }
    return vec4<f32>(color, output_alpha);
}
