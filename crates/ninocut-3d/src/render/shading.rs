//! Material evaluation and the renderer's simple lighting model.
//!
//! # Lighting model
//!
//! Diffuse: `base_color * (1 - metallic) * occluded_ambient + sum(N·L *
//! light_color * intensity * attenuation)`.
//!
//! Specular: a Blinn-Phong approximation of the metallic-roughness lobe with
//! `specular_color = mix(0.04, base_color, metallic)`, exponent
//! `2 / roughness² - 2`, and strength `(1 - roughness)²`. This is a documented
//! approximation, not a physically based BRDF.
//!
//! Emissive `emissiveFactor` (optionally modulated by the emissive texture) is
//! added after lighting. Occlusion multiplies ambient light only. Image-based
//! lighting and transmission are not implemented.
//!
//! # Punctual lights
//!
//! Directional lights illuminate every fragment. Point and spot lights use the
//! glTF distance attenuation `1 / max(d², 1e-4)`, multiplied by
//! `(1 - (d / range)^4)²` when the light declares a range. Spot lights further
//! multiply by a linear cone falloff between the inner and outer cone angles.
//! No shadow maps are evaluated.
//!
//! # Normal maps
//!
//! Normal maps are sampled with the perspective-correct normal-map UV set and
//! decoded as linear data. The tangent basis is built from the triangle's world
//! positions and UVs, orthonormalized against the interpolated vertex normal,
//! falling back to a deterministic basis when the UVs are degenerate.

use ninocut_core::{Color, Vec3};

use crate::math::Vec3Ext;
use crate::model::{AlphaMode, MagFilter, WrappingMode};
use crate::render::raster::Fragment;
use crate::texture::{DecodedImage, ImageSampler, TextureColorSpace};

/// A directional light. `direction` is the direction the light travels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirectionalLight {
    pub direction: Vec3,
    pub color: Color,
    pub intensity: f32,
}

impl DirectionalLight {
    /// Create a light traveling in `direction`.
    #[must_use]
    pub fn new(direction: Vec3, color: Color, intensity: f32) -> Self {
        Self {
            direction,
            color,
            intensity,
        }
    }
}

/// Ambient and scene lighting for one render.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lighting {
    /// Constant diffuse irradiance, linear RGB. Alpha is ignored.
    pub ambient: Color,
    /// Use `KHR_lights_punctual` lights attached to scene nodes.
    pub use_scene_lights: bool,
    /// Fallback key light, used only when the scene contributes no punctual
    /// light. It is never added on top of scene lights.
    pub key_light: Option<DirectionalLight>,
    /// Multiplier applied to scene light intensity. glTF directional intensity
    /// is in lux and point/spot intensity is in candela; this keeps the model
    /// relative while staying deterministic.
    pub intensity_scale: f32,
}

impl Default for Lighting {
    fn default() -> Self {
        Self {
            ambient: Color::new(0.2, 0.2, 0.2, 1.0),
            use_scene_lights: true,
            key_light: Some(DirectionalLight::new(
                Vec3::new(-0.5, -1.0, -0.5),
                Color::WHITE,
                1.0,
            )),
            intensity_scale: 1.0,
        }
    }
}

/// A punctual light resolved to scene space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ResolvedLight {
    Directional {
        direction: Vec3,
        color: Vec3,
        intensity: f32,
    },
    Point {
        position: Vec3,
        range: Option<f32>,
        color: Vec3,
        intensity: f32,
    },
    Spot {
        position: Vec3,
        direction: Vec3,
        range: Option<f32>,
        inner_cos: f32,
        outer_cos: f32,
        color: Vec3,
        intensity: f32,
    },
}

/// Texture binding for a prepared material.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TextureBinding {
    /// Index into the decoded image table.
    pub image: usize,
    pub sampler: ImageSampler,
    pub tex_coord: u32,
    pub color_space: TextureColorSpace,
}

/// Textures resolved for one rasterized triangle.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FragmentTextures<'a> {
    pub base_color: Option<(&'a DecodedImage, ImageSampler)>,
    pub metallic_roughness: Option<(&'a DecodedImage, ImageSampler)>,
    pub normal: Option<(&'a DecodedImage, ImageSampler)>,
    pub occlusion: Option<(&'a DecodedImage, ImageSampler)>,
    pub emissive: Option<(&'a DecodedImage, ImageSampler)>,
}

/// World-space tangent and bitangent of one triangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TangentFrame {
    pub tangent: Vec3,
    pub bitangent: Vec3,
}

impl TangentFrame {
    pub const ZERO: Self = Self {
        tangent: Vec3::ZERO,
        bitangent: Vec3::ZERO,
    };

    /// Build an orthonormal frame against `normal`, or a deterministic
    /// fallback when the stored vectors are degenerate.
    pub fn orthonormal(self, normal: Vec3) -> Self {
        let normal = normal.normalize_or(Vec3::new(0.0, 0.0, 1.0));
        let mut tangent = self.tangent.sub(normal.scale(normal.dot(self.tangent)));
        if tangent.length() <= 1.0e-8 {
            let helper = if normal.x.abs() < 0.9 {
                Vec3::new(1.0, 0.0, 0.0)
            } else {
                Vec3::new(0.0, 1.0, 0.0)
            };
            tangent = helper.cross(normal).normalize_or(Vec3::new(1.0, 0.0, 0.0));
        } else {
            tangent = tangent.normalize_or(Vec3::new(1.0, 0.0, 0.0));
        }
        let handedness = if normal.cross(tangent).dot(self.bitangent) < 0.0 {
            -1.0
        } else {
            1.0
        };
        Self {
            tangent,
            bitangent: normal.cross(tangent).scale(handedness),
        }
    }
}

/// Material values resolved once before rasterization.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PreparedMaterial {
    pub base_color: Color,
    pub metallic: f32,
    pub roughness: f32,
    pub emissive: Vec3,
    pub alpha_mode: AlphaMode,
    pub alpha_cutoff: f32,
    pub double_sided: bool,
    pub base_color_texture: Option<TextureBinding>,
    pub metallic_roughness_texture: Option<TextureBinding>,
    pub normal_texture: Option<TextureBinding>,
    pub normal_scale: f32,
    pub occlusion_texture: Option<TextureBinding>,
    pub occlusion_strength: f32,
    pub emissive_texture: Option<TextureBinding>,
}

impl PreparedMaterial {
    pub fn default_material() -> Self {
        Self {
            // glTF's default material is white with metallic and roughness 1.
            base_color: Color::WHITE,
            metallic: 1.0,
            roughness: 1.0,
            emissive: Vec3::ZERO,
            alpha_mode: AlphaMode::Opaque,
            alpha_cutoff: 0.5,
            double_sided: false,
            base_color_texture: None,
            metallic_roughness_texture: None,
            normal_texture: None,
            normal_scale: 1.0,
            occlusion_texture: None,
            occlusion_strength: 1.0,
            emissive_texture: None,
        }
    }

    pub fn sampler_defaults() -> ImageSampler {
        ImageSampler {
            wrap_s: WrappingMode::Repeat,
            wrap_t: WrappingMode::Repeat,
            mag_filter: MagFilter::Linear,
        }
    }
}

/// Evaluate one fragment.
pub(crate) fn shade(
    material: &PreparedMaterial,
    textures: FragmentTextures<'_>,
    tangent_frame: TangentFrame,
    fragment: &Fragment,
    eye: Vec3,
    lighting: &Lighting,
    lights: &[ResolvedLight],
) -> Color {
    let mut base = material.base_color;
    let mut alpha = base.a;
    if let Some((texture, sampler)) = textures.base_color {
        let texel = texture.sample(fragment.uv, sampler);
        base = Color::new(
            base.r * texel[0],
            base.g * texel[1],
            base.b * texel[2],
            base.a,
        );
        alpha *= texel[3];
    }

    let mut metallic = material.metallic.clamp(0.0, 1.0);
    let mut roughness = material.roughness.clamp(0.0, 1.0);
    if let Some((texture, sampler)) = textures.metallic_roughness {
        let texel = texture.sample(fragment.uv, sampler);
        roughness *= texel[1].clamp(0.0, 1.0);
        metallic *= texel[2].clamp(0.0, 1.0);
        metallic = metallic.clamp(0.0, 1.0);
        roughness = roughness.clamp(0.0, 1.0);
    }

    let mut emissive = Vec3::new(
        material.emissive.x.max(0.0),
        material.emissive.y.max(0.0),
        material.emissive.z.max(0.0),
    );
    if let Some((texture, sampler)) = textures.emissive {
        let texel = texture.sample(fragment.uv, sampler);
        emissive = Vec3::new(
            emissive.x * texel[0],
            emissive.y * texel[1],
            emissive.z * texel[2],
        );
    }

    let mut occlusion = 1.0f32;
    if let Some((texture, sampler)) = textures.occlusion {
        let texel = texture.sample(fragment.uv, sampler);
        let strength = material.occlusion_strength.clamp(0.0, 1.0);
        occlusion = 1.0 + strength * (texel[0].clamp(0.0, 1.0) - 1.0);
    }

    let geometric_normal = fragment
        .normal
        .normalize_or(Vec3::new(0.0, 0.0, 1.0));
    let normal = textures.normal.map_or(geometric_normal, |(texture, sampler)| {
        let texel = texture.sample(fragment.uv_normal, sampler);
        let scale = if material.normal_scale.is_finite() {
            material.normal_scale
        } else {
            1.0
        };
        let frame = tangent_frame.orthonormal(geometric_normal);
        let mapped = frame
            .tangent
            .scale((texel[0] * 2.0 - 1.0) * scale)
            .add(frame.bitangent.scale((texel[1] * 2.0 - 1.0) * scale))
            .add(geometric_normal.scale(texel[2] * 2.0 - 1.0));
        mapped.normalize_or(geometric_normal)
    });

    let view = eye.sub(fragment.world).normalize_or(Vec3::new(0.0, 0.0, 1.0));
    let specular_color = Vec3::new(
        0.04 + (base.r - 0.04) * metallic,
        0.04 + (base.g - 0.04) * metallic,
        0.04 + (base.b - 0.04) * metallic,
    );
    let shininess = (2.0 / (roughness * roughness + 1.0e-4) - 2.0).clamp(1.0, 4096.0);
    let specular_strength = (1.0 - roughness).max(0.0).powi(2);

    let mut diffuse_irradiance = Vec3::new(
        lighting.ambient.r.max(0.0) * occlusion,
        lighting.ambient.g.max(0.0) * occlusion,
        lighting.ambient.b.max(0.0) * occlusion,
    );
    let mut specular = Vec3::ZERO;

    for light in lights {
        let Some(sample) = sample_light(*light, fragment.world) else {
            continue;
        };
        let intensity = sample.intensity.max(0.0);
        if intensity <= 0.0 {
            continue;
        }
        let color = Vec3::new(
            sample.color.x.max(0.0),
            sample.color.y.max(0.0),
            sample.color.z.max(0.0),
        );
        let n_dot_l = normal.dot(sample.direction).max(0.0);
        if n_dot_l > 0.0 {
            let irradiance = n_dot_l * intensity * sample.attenuation;
            diffuse_irradiance = diffuse_irradiance.add(color.scale(irradiance));
            let halfway = sample.direction.add(view).normalize_or(sample.direction);
            let n_dot_h = normal.dot(halfway).max(0.0);
            let specular_term = n_dot_h.powf(shininess) * specular_strength * irradiance;
            specular = specular.add(Vec3::new(
                specular_color.x * color.x * specular_term,
                specular_color.y * color.y * specular_term,
                specular_color.z * color.z * specular_term,
            ));
        }
    }

    let diffuse_scale = 1.0 - metallic;
    let color = Vec3::new(
        base.r * diffuse_scale * diffuse_irradiance.x + specular.x + emissive.x,
        base.g * diffuse_scale * diffuse_irradiance.y + specular.y + emissive.y,
        base.b * diffuse_scale * diffuse_irradiance.z + specular.z + emissive.z,
    );

    Color::new(color.x, color.y, color.z, alpha.clamp(0.0, 1.0))
}

struct LightSample {
    direction: Vec3,
    color: Vec3,
    intensity: f32,
    attenuation: f32,
}

fn sample_light(light: ResolvedLight, world: Vec3) -> Option<LightSample> {
    match light {
        ResolvedLight::Directional {
            direction,
            color,
            intensity,
        } => {
            let direction = direction.scale(-1.0).normalize_or(Vec3::ZERO);
            if direction.length() <= 1.0e-8 || intensity <= 0.0 {
                return None;
            }
            Some(LightSample {
                direction,
                color,
                intensity,
                attenuation: 1.0,
            })
        }
        ResolvedLight::Point {
            position,
            range,
            color,
            intensity,
        } => {
            let offset = position.sub(world);
            let distance = offset.length();
            let direction = offset.normalize_or(Vec3::ZERO);
            if direction.length() <= 1.0e-8 || intensity <= 0.0 {
                return None;
            }
            Some(LightSample {
                direction,
                color,
                intensity,
                attenuation: point_attenuation(distance, range),
            })
        }
        ResolvedLight::Spot {
            position,
            direction,
            range,
            inner_cos,
            outer_cos,
            color,
            intensity,
        } => {
            let offset = position.sub(world);
            let distance = offset.length();
            let to_light = offset.normalize_or(Vec3::ZERO);
            if to_light.length() <= 1.0e-8 || intensity <= 0.0 {
                return None;
            }
            let cos_angle = direction.scale(-1.0).normalize_or(Vec3::ZERO).dot(to_light);
            let cone = spot_attenuation(cos_angle, inner_cos, outer_cos);
            if cone <= 0.0 {
                return None;
            }
            Some(LightSample {
                direction: to_light,
                color,
                intensity,
                attenuation: point_attenuation(distance, range) * cone,
            })
        }
    }
}

fn point_attenuation(distance: f32, range: Option<f32>) -> f32 {
    if !distance.is_finite() {
        return 0.0;
    }
    let squared = (distance * distance).max(1.0e-4);
    let mut attenuation = squared.recip();
    if let Some(range) = range {
        if range.is_finite() && range > 0.0 {
            let ratio = (distance / range).clamp(0.0, 1.0);
            let cutoff = (1.0 - ratio * ratio * ratio * ratio).max(0.0);
            attenuation *= cutoff * cutoff;
        }
    }
    attenuation
}

fn spot_attenuation(cos_angle: f32, inner_cos: f32, outer_cos: f32) -> f32 {
    if !cos_angle.is_finite() {
        return 0.0;
    }
    let span = inner_cos - outer_cos;
    if span.abs() <= 1.0e-6 {
        return if cos_angle >= outer_cos { 1.0 } else { 0.0 };
    }
    ((cos_angle - outer_cos) / span).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::{TangentFrame, point_attenuation, spot_attenuation};
    use crate::math::Vec3Ext;
    use ninocut_core::Vec3;

    #[test]
    fn point_attenuation_follows_inverse_square() {
        let near = point_attenuation(1.0, None);
        let far = point_attenuation(2.0, None);
        assert!((near - 1.0).abs() < 1.0e-6);
        assert!((far - 0.25).abs() < 1.0e-6);
    }

    #[test]
    fn range_cuts_point_light_off() {
        assert!(point_attenuation(2.0, Some(2.0)) <= 1.0e-6);
        assert!(point_attenuation(1.0, Some(2.0)) > 0.0);
    }

    #[test]
    fn spot_cone_falls_off_between_angles() {
        let inner = 0.94f32;
        let outer = 0.8f32;
        assert!((spot_attenuation(1.0, inner, outer) - 1.0).abs() < 1.0e-6);
        assert!((spot_attenuation(0.8, inner, outer)).abs() < 1.0e-6);
        let middle = spot_attenuation(0.87, inner, outer);
        assert!(middle > 0.0 && middle < 1.0);
    }

    #[test]
    fn tangent_frame_is_orthonormal_or_falls_back() {
        let frame = TangentFrame {
            tangent: Vec3::new(1.0, 0.0, 0.0),
            bitangent: Vec3::new(0.0, 1.0, 0.0),
        }
        .orthonormal(Vec3::new(0.0, 0.0, 1.0));
        assert!((frame.tangent.x - 1.0).abs() < 1.0e-6);
        assert!((frame.bitangent.y - 1.0).abs() < 1.0e-6);

        let fallback = TangentFrame::ZERO.orthonormal(Vec3::new(0.0, 1.0, 0.0));
        assert!(fallback.tangent.length() > 0.9);
        assert!(fallback.bitangent.length() > 0.9);
    }
}