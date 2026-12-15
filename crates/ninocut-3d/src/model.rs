//! Owned, renderer-ready glTF model.
//!
//! Array indices are the glTF indices of the source asset. They are
//! deterministic and stable for a given file; the importer never reorders or
//! deduplicates entries. The importer validates hierarchy links, so every
//! `parent`/`children` reference points at an existing node.

use ninocut_core::{Vec2, Vec3};
use serde::Serialize;

use crate::error::{ImportContext, TransformError};
use crate::math::{Aabb, LocalTransform, Mat4, Quat};

/// Metadata from the glTF `asset` object.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AssetInfo {
    pub version: String,
    pub generator: Option<String>,
    pub copyright: Option<String>,
}

/// One glTF buffer and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BufferInfo {
    pub name: Option<String>,
    pub byte_length: usize,
    pub uri: Option<String>,
}

/// A scene's root nodes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scene {
    pub name: Option<String>,
    pub nodes: Vec<usize>,
}

/// A node in the imported hierarchy.
#[derive(Debug, Clone)]
pub struct Node {
    pub name: Option<String>,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub local_transform: LocalTransform,
    pub mesh: Option<usize>,
    pub skin: Option<usize>,
    pub camera: Option<usize>,
    pub light: Option<usize>,
    pub weights: Option<Vec<f32>>,
}

/// A glTF mesh, containing one or more primitives.
#[derive(Debug, Clone)]
pub struct Mesh {
    pub name: Option<String>,
    pub primitives: Vec<Primitive>,
    pub weights: Option<Vec<f32>>,
}

/// Rendering mode of a primitive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PrimitiveMode {
    Points,
    Lines,
    LineLoop,
    LineStrip,
    Triangles,
    TriangleStrip,
    TriangleFan,
}

/// Renderer-ready geometry for one glTF primitive.
#[derive(Debug, Clone)]
pub struct Primitive {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    /// All `TEXCOORD_n` sets in ascending set order. Missing sets are empty.
    pub tex_coords: Vec<Vec<Vec2>>,
    /// `JOINTS_0`, when present.
    pub joints_0: Option<Vec<[u16; 4]>>,
    /// `WEIGHTS_0`, when present.
    pub weights_0: Option<Vec<[f32; 4]>>,
    /// Index buffer. Always populated; non-indexed primitives receive the
    /// sequential range `0..vertex_count`.
    pub indices: Vec<u32>,
    /// Whether the source primitive supplied an index accessor.
    pub indexed: bool,
    pub mode: PrimitiveMode,
    pub material: Option<usize>,
    pub bounds: Aabb,
    /// Number of authored morph targets; their geometry is not imported.
    pub morph_target_count: usize,
}

impl Primitive {
    #[must_use]
    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }
}

/// Alpha interpretation for PBR materials.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AlphaMode {
    #[default]
    Opaque,
    Mask,
    Blend,
}

/// A texture reference with its UV set and optional channel modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct TextureRef {
    pub texture: usize,
    pub tex_coord: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strength: Option<f32>,
}

/// Metallic-roughness PBR material.
#[derive(Debug, Clone, PartialEq)]
pub struct Material {
    pub name: Option<String>,
    pub base_color_factor: [f32; 4],
    pub metallic_factor: f32,
    pub roughness_factor: f32,
    pub emissive_factor: Vec3,
    pub alpha_mode: AlphaMode,
    pub alpha_cutoff: Option<f32>,
    pub double_sided: bool,
    pub base_color_texture: Option<TextureRef>,
    pub metallic_roughness_texture: Option<TextureRef>,
    pub normal_texture: Option<TextureRef>,
    pub occlusion_texture: Option<TextureRef>,
    pub emissive_texture: Option<TextureRef>,
}

impl Default for Material {
    fn default() -> Self {
        Self {
            name: None,
            base_color_factor: [1.0, 1.0, 1.0, 1.0],
            metallic_factor: 1.0,
            roughness_factor: 1.0,
            emissive_factor: Vec3::ZERO,
            alpha_mode: AlphaMode::Opaque,
            alpha_cutoff: None,
            double_sided: false,
            base_color_texture: None,
            metallic_roughness_texture: None,
            normal_texture: None,
            occlusion_texture: None,
            emissive_texture: None,
        }
    }
}

/// Recognized encoded image container formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageFormat {
    Png,
    Jpeg,
    WebP,
    Ktx2,
    Unknown,
}

impl ImageFormat {
    #[must_use]
    pub fn detect(mime_type: Option<&str>, bytes: Option<&[u8]>) -> Self {
        if let Some(mime_type) = mime_type {
            match mime_type.to_ascii_lowercase().as_str() {
                "image/png" => return Self::Png,
                "image/jpeg" | "image/jpg" => return Self::Jpeg,
                "image/webp" => return Self::WebP,
                "image/ktx2" => return Self::Ktx2,
                _ => {}
            }
        }
        let Some(bytes) = bytes else {
            return Self::Unknown;
        };
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Self::Png
        } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            Self::Jpeg
        } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
            Self::WebP
        } else if bytes.starts_with(&[
            0xab, 0x4b, 0x54, 0x58, 0x20, 0x32, 0x30, 0xbb, 0x0d, 0x0a, 0x1a, 0x0a,
        ]) {
            Self::Ktx2
        } else {
            Self::Unknown
        }
    }
}

/// Where an image's encoded bytes came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageSource {
    BufferView { buffer_view: usize },
    Uri(String),
}

/// One glTF image. `bytes` is `None` only when an external image is missing.
#[derive(Debug, Clone)]
pub struct Image {
    pub name: Option<String>,
    pub mime_type: Option<String>,
    pub format: ImageFormat,
    pub bytes: Option<Vec<u8>>,
    pub source: ImageSource,
}

/// Sampler filtering modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MagFilter {
    Nearest,
    Linear,
}

/// Sampler minification modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MinFilter {
    Nearest,
    Linear,
    NearestMipmapNearest,
    LinearMipmapNearest,
    NearestMipmapLinear,
    LinearMipmapLinear,
}

/// Texture coordinate wrapping modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WrappingMode {
    ClampToEdge,
    MirroredRepeat,
    Repeat,
}

/// A glTF texture and the sampler used to read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Texture {
    pub name: Option<String>,
    pub sampler: Option<usize>,
    pub source: Option<usize>,
}

/// Sampler metadata. `None` filters mean the renderer's default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sampler {
    pub name: Option<String>,
    pub mag_filter: Option<MagFilter>,
    pub min_filter: Option<MinFilter>,
    pub wrap_s: WrappingMode,
    pub wrap_t: WrappingMode,
}

impl Default for Sampler {
    fn default() -> Self {
        Self {
            name: None,
            mag_filter: None,
            min_filter: None,
            wrap_s: WrappingMode::Repeat,
            wrap_t: WrappingMode::Repeat,
        }
    }
}

/// Perspective or orthographic camera projection.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CameraProjection {
    Perspective {
        #[serde(skip_serializing_if = "Option::is_none")]
        aspect_ratio: Option<f32>,
        yfov: f32,
        #[serde(skip_serializing_if = "Option::is_none")]
        zfar: Option<f32>,
        znear: f32,
    },
    Orthographic {
        xmag: f32,
        ymag: f32,
        zfar: f32,
        znear: f32,
    },
}

/// A glTF camera.
#[derive(Debug, Clone, PartialEq)]
pub struct Camera {
    pub name: Option<String>,
    pub projection: CameraProjection,
}

/// Punctual light kind from `KHR_lights_punctual`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LightKind {
    Directional,
    Point,
    Spot {
        inner_cone_angle: f32,
        outer_cone_angle: f32,
    },
}

/// A punctual light.
#[derive(Debug, Clone, PartialEq)]
pub struct Light {
    pub name: Option<String>,
    pub color: Vec3,
    pub intensity: f32,
    pub range: Option<f32>,
    pub kind: LightKind,
}

/// A skin with joints and inverse bind matrices.
#[derive(Debug, Clone)]
pub struct Skin {
    pub name: Option<String>,
    pub joints: Vec<usize>,
    pub inverse_bind_matrices: Vec<Mat4>,
    pub skeleton: Option<usize>,
}

/// A property animated by a channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimationProperty {
    Translation,
    Rotation,
    Scale,
    Weights,
}

/// Interpolation algorithm for keyframes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimationInterpolation {
    Linear,
    Step,
    CubicSpline,
}

/// Sampled keyframe values.
///
/// For `CubicSpline`, the value list contains the glTF triplets
/// `in-tangent, value, out-tangent` per keyframe, in the same order.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AnimationOutput {
    Translations { values: Vec<Vec3> },
    Rotations { values: Vec<Quat> },
    Scales { values: Vec<Vec3> },
    Weights {
        values: Vec<f32>,
        values_per_keyframe: usize,
    },
}

impl AnimationOutput {
    #[must_use]
    pub fn value_count(&self) -> usize {
        match self {
            Self::Translations { values } => values.len(),
            Self::Rotations { values } => values.len(),
            Self::Scales { values } => values.len(),
            Self::Weights { values, .. } => values.len(),
        }
    }
}

/// Keyframe input times and output values.
#[derive(Debug, Clone, PartialEq)]
pub struct AnimationSampler {
    /// Keyframe times in seconds, converted exactly from their `f32` source.
    pub input: Vec<f64>,
    pub output: AnimationOutput,
    pub interpolation: AnimationInterpolation,
}

/// One animation channel targeting a node property.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnimationChannel {
    pub node: usize,
    pub property: AnimationProperty,
    pub sampler: usize,
}

/// A glTF animation.
#[derive(Debug, Clone)]
pub struct Animation {
    pub name: Option<String>,
    pub channels: Vec<AnimationChannel>,
    pub samplers: Vec<AnimationSampler>,
}

/// Severity of a non-fatal import diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Info,
    Warning,
    Error,
}

/// A machine-readable note about a partially imported or missing feature.
#[derive(Debug, Clone, Serialize)]
pub struct Diagnostic {
    pub severity: DiagnosticSeverity,
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<ImportContext>,
}

/// Counts, global bounds, and diagnostics for an imported model.
#[derive(Debug, Clone, Serialize)]
pub struct ModelSummary {
    pub asset_version: String,
    pub generator: Option<String>,
    pub scene_count: usize,
    pub node_count: usize,
    pub mesh_count: usize,
    pub primitive_count: usize,
    pub material_count: usize,
    pub image_count: usize,
    pub texture_count: usize,
    pub sampler_count: usize,
    pub camera_count: usize,
    pub light_count: usize,
    pub skin_count: usize,
    pub animation_count: usize,
    pub buffer_count: usize,
    pub default_scene: Option<usize>,
    pub root_node_count: usize,
    pub bounds: Option<Aabb>,
    pub missing_resources: Vec<Diagnostic>,
    pub diagnostics: Vec<Diagnostic>,
    pub extensions_used: Vec<String>,
    pub extensions_required: Vec<String>,
}

/// The complete imported 3D scene.
#[derive(Debug, Clone, Default)]
pub struct Scene3D {
    pub asset: AssetInfo,
    pub scenes: Vec<Scene>,
    pub default_scene: Option<usize>,
    pub nodes: Vec<Node>,
    pub meshes: Vec<Mesh>,
    pub materials: Vec<Material>,
    pub images: Vec<Image>,
    pub textures: Vec<Texture>,
    pub samplers: Vec<Sampler>,
    pub cameras: Vec<Camera>,
    pub lights: Vec<Light>,
    pub skins: Vec<Skin>,
    pub animations: Vec<Animation>,
    pub buffers: Vec<BufferInfo>,
    pub extensions_used: Vec<String>,
    pub extensions_required: Vec<String>,
    pub diagnostics: Vec<Diagnostic>,
}

impl Scene3D {
    /// Resolve a node's world transform by walking its parent chain.
    ///
    /// The importer rejects cycles, but this helper re-checks so a manually
    /// modified model cannot loop forever.
    pub fn node_world_transform(&self, node: usize) -> Result<Mat4, TransformError> {
        let mut world = Mat4::identity();
        let mut current = Some(node);
        let mut steps = 0usize;

        while let Some(index) = current {
            if steps > self.nodes.len() {
                return Err(TransformError::HierarchyCycle(node));
            }
            let current_node = self
                .nodes
                .get(index)
                .ok_or(TransformError::NodeOutOfRange(index))?;
            world = current_node.local_transform.to_matrix().mul(world);
            current = current_node.parent;
            steps += 1;
        }

        Ok(world)
    }

    /// World-space bounds of every mesh instance in the node table. When no
    /// node instantiates a mesh, the raw mesh bounds are used instead.
    #[must_use]
    pub fn mesh_bounds(&self) -> Option<Aabb> {
        let mut bounds = Aabb::empty();
        let mut included_node = false;

        for (index, node) in self.nodes.iter().enumerate() {
            let Some(mesh_index) = node.mesh else {
                continue;
            };
            let Some(mesh) = self.meshes.get(mesh_index) else {
                continue;
            };
            let world = self
                .node_world_transform(index)
                .unwrap_or_else(|_| node.local_transform.to_matrix());
            for primitive in &mesh.primitives {
                bounds = bounds.union(primitive.bounds.transform(world));
            }
            included_node = true;
        }

        if !included_node {
            for mesh in &self.meshes {
                for primitive in &mesh.primitives {
                    bounds = bounds.union(primitive.bounds);
                }
            }
        }

        (!bounds.is_empty()).then_some(bounds)
    }

    /// Machine-readable inspection data: counts, bounds, and diagnostics.
    #[must_use]
    pub fn summary(&self) -> ModelSummary {
        let primitive_count = self
            .meshes
            .iter()
            .map(|mesh| mesh.primitives.len())
            .sum();
        let root_node_count = self
            .default_scene
            .and_then(|index| self.scenes.get(index))
            .map_or_else(
                || self.nodes.iter().filter(|node| node.parent.is_none()).count(),
                |scene| scene.nodes.len(),
            );
        let missing_resources = self
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == "missing_external_resource")
            .cloned()
            .collect();

        ModelSummary {
            asset_version: self.asset.version.clone(),
            generator: self.asset.generator.clone(),
            scene_count: self.scenes.len(),
            node_count: self.nodes.len(),
            mesh_count: self.meshes.len(),
            primitive_count,
            material_count: self.materials.len(),
            image_count: self.images.len(),
            texture_count: self.textures.len(),
            sampler_count: self.samplers.len(),
            camera_count: self.cameras.len(),
            light_count: self.lights.len(),
            skin_count: self.skins.len(),
            animation_count: self.animations.len(),
            buffer_count: self.buffers.len(),
            default_scene: self.default_scene,
            root_node_count,
            bounds: self.mesh_bounds(),
            missing_resources,
            diagnostics: self.diagnostics.clone(),
            extensions_used: self.extensions_used.clone(),
            extensions_required: self.extensions_required.clone(),
        }
    }
}
