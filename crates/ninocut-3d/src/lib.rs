//! glTF 2.0 / GLB import and the renderer-ready 3D data model for NinoCut.
//!
//! The importer turns a glTF asset into an owned [`Scene3D`]. Geometry,
//! materials, images, textures, cameras, punctual lights, skins, and animation
//! samplers are copied into plain Rust values so the renderer never needs to
//! hold on to the glTF document. Encoded image bytes are preserved without
//! decoding; image decoding belongs to the renderer.
//!
//! The importer accepts glTF 2.0 JSON with external or embedded buffers and
//! binary glTF (GLB) 2.0. External URIs are resolved relative to the asset
//! directory and may not escape it.
//!
//! # Current limits
//!
//! - Morph target geometry is not imported; weight animation data is preserved
//!   and a diagnostic reports each skipped morph target.
//! - Tangent and vertex-color attributes are not imported; they are reported as
//!   diagnostics.
//! - Material and texture extensions such as `KHR_materials_unlit`,
//!   `KHR_texture_transform`, and compressed-texture extensions are not
//!   interpreted. Required unknown extensions fail the import; optional ones
//!   produce a warning.
//! - Images stay encoded until render time. The CPU renderer decodes PNG
//!   color textures as sRGB and normal, metallic-roughness, and occlusion maps
//!   as linear data; other formats are reported as unsupported.
//! - Animation samplers are imported as data and evaluated deterministically by
//!   the `animation` module at an exact rational time or frame index. Morph
//!   target geometry is still not imported, so sampled morph weights are data
//!   for later evaluation.
//!
//! # Rendering
//!
//! The `render` module walks an imported scene, applies node transforms and
//! linear-blend skinning, and rasterizes triangles on the CPU with near/far
//! clipping, back-face culling, a depth buffer, perspective-correct attributes,
//! tangent-space normal mapping, and directional, point, and spot lighting. It
//! produces `ninocut_render::Frame` values and needs no GPU, window, or
//! network. `render_animated_scene` applies an explicit `AnimationPlayback`
//! before rendering. The optional `gpu` module offers the same scene and frame
//! contract through wgpu when a Vulkan or DX12 adapter is available, including
//! textures, normal mapping, metallic-roughness shading, all three punctual
//! light kinds, alpha modes, depth testing, skins, and animation playback;
//! node transforms and skinning are still evaluated deterministically on the
//! CPU. The CPU path stays the reference and fallback when no device can be
//! created or a GPU render fails.

pub mod animation;
pub mod camera;
pub mod error;
pub mod geometry;
pub mod gpu;
pub mod import;
pub mod math;
pub mod model;
pub mod render;
pub mod texture;

pub use camera::{DEFAULT_ZFAR, ProjectedPoint, Projection, ViewCamera};
pub use animation::{
    AnimationError, AnimationErrorCode, AnimationPlayback, animation_duration, apply_animation,
    apply_playback,
};
pub use error::{ImportContext, ImportError, ImportErrorCode, TransformError};
pub use geometry::{
    GeometryError, GeometryErrorCode, MAX_GEOMETRY_SUBDIVISIONS, cube, plane, uv_sphere,
};
pub use gpu::{
    GpuAdapterInfo, GpuSceneOptions, GpuSceneRenderer, gpu_adapter_info, gpu_available,
    render_gpu_scene,
};
pub use import::{import_bytes, import_path};
pub use math::{Aabb, LocalTransform, Mat4, Quat, Trs};
pub use ninocut_core::{Vec2, Vec3};
pub use render::{
    CullMode, DirectionalLight, Lighting, MAX_SCENE_LIGHTS, RenderDiagnostic, RenderError,
    RenderErrorCode, RenderOptions, RenderOutput, RenderReport, render_animated_frame,
    render_animated_scene, render_frame, render_scene,
};
pub use texture::{
    DecodedImage, ImageSampler, TextureColorSpace, decode_image, decode_image_with_color_space,
    decode_png, decode_png_with_color_space,
};
pub use model::{
    AlphaMode, Animation, AnimationChannel, AnimationInterpolation, AnimationOutput,
    AnimationProperty, AnimationSampler, AssetInfo, BufferInfo, Camera, CameraProjection,
    Diagnostic, DiagnosticSeverity, Image, ImageFormat, ImageSource, Light, LightKind, MagFilter,
    Material, Mesh, MinFilter, ModelSummary, Node, Primitive, PrimitiveMode, Sampler, Scene,
    Scene3D, Skin, Texture, TextureRef, WrappingMode,
};
