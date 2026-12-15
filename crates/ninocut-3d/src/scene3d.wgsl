// Forward renderer for imported glTF scenes drawn to an offscreen RGBA8 sRGB
// target. The CPU side bakes world transforms into the vertex positions, so
// this shader only applies the camera view-projection. Lighting mirrors the
// factor-only subset of the CPU reference shading model: ambient plus up to
// eight directional lights with a Blinn-Phong specular term.

const MAX_LIGHTS: u32 = 8u;

struct SceneUniform {
    view_projection: mat4x4<f32>,
    eye_position: vec4<f32>,
    ambient: vec4<f32>,
    light_count: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
    // xyz is the direction toward the light, w is the intensity.
    light_directions: array<vec4<f32>, 8>,
    light_colors: array<vec4<f32>, 8>,
};

@group(0) @binding(0) var<uniform> scene: SceneUniform;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) emissive: vec3<f32>,
    // Negative selects alpha blending; non-negative is an alpha cutoff.
    @location(4) alpha_cutoff: f32,
    @location(5) metallic: f32,
    @location(6) roughness: f32,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) emissive: vec3<f32>,
    @location(4) alpha_cutoff: f32,
    @location(5) metallic: f32,
    @location(6) roughness: f32,
};

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    var output: VertexOutput;
    output.clip_position = scene.view_projection * vec4<f32>(input.position, 1.0);
    output.world_position = input.position;
    output.normal = input.normal;
    output.color = input.color;
    output.emissive = input.emissive;
    output.alpha_cutoff = input.alpha_cutoff;
    output.metallic = input.metallic;
    output.roughness = input.roughness;
    return output;
}

@fragment
fn fs_main(
    input: VertexOutput,
    @builtin(front_facing) front_facing: bool,
) -> @location(0) vec4<f32> {
    var alpha = input.color.a;
    if (input.alpha_cutoff >= 0.0) {
        if (alpha < input.alpha_cutoff) {
            discard;
        }
        alpha = 1.0;
    }

    var normal = normalize(input.normal);
    if (!front_facing) {
        normal = -normal;
    }

    let base = input.color.rgb;
    let metallic = clamp(input.metallic, 0.0, 1.0);
    let roughness = clamp(input.roughness, 0.0, 1.0);
    let view = normalize(scene.eye_position.xyz - input.world_position);
    let specular_color = mix(vec3<f32>(0.04, 0.04, 0.04), base, metallic);
    let shininess = clamp(2.0 / (roughness * roughness + 1.0e-4) - 2.0, 1.0, 4096.0);
    let specular_strength = pow(max(1.0 - roughness, 0.0), 2.0);

    var diffuse = scene.ambient.rgb;
    var specular = vec3<f32>(0.0);
    for (var index = 0u; index < MAX_LIGHTS; index = index + 1u) {
        if (index >= scene.light_count) {
            break;
        }
        let direction = scene.light_directions[index].xyz;
        let intensity = scene.light_directions[index].w;
        let light_color = scene.light_colors[index].rgb;
        let n_dot_l = max(dot(normal, direction), 0.0);
        if (n_dot_l > 0.0) {
            let irradiance = n_dot_l * intensity;
            diffuse = diffuse + light_color * irradiance;
            let halfway = normalize(direction + view);
            let n_dot_h = max(dot(normal, halfway), 0.0);
            specular = specular
                + specular_color
                    * light_color
                    * pow(n_dot_h, shininess)
                    * specular_strength
                    * irradiance;
        }
    }

    let diffuse_scale = 1.0 - metallic;
    let emissive = max(input.emissive, vec3<f32>(0.0, 0.0, 0.0));
    let color = base * diffuse_scale * diffuse + specular + emissive;
    return vec4<f32>(color, alpha);
}
