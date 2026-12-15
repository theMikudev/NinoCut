//! CPU software 3D rendering for imported glTF scenes.
//!
//! # Pipeline
//!
//! 1. The selected glTF scene (the default scene, or scene 0) is walked in
//!    depth-first order, composing local TRS or matrix transforms.
//! 2. Each mesh node becomes one draw instance. Primitives may be indexed or
//!    non-indexed; triangles, triangle strips, and triangle fans are supported.
//! 3. Vertices are transformed to world space, optionally with linear-blend
//!    skinning, then to clip space.
//! 4. Triangles are clipped against the near and far planes, projected to the
//!    viewport, back-face culled, and rasterized with a depth buffer and
//!    perspective-correct normal, UV, and world-position interpolation.
//! 5. Fragments are shaded with the material factors and the simple directional
//!    plus ambient model documented in the `shading` module.
//!
//! Clipping follows the wgpu/glTF depth convention: `z` in `[0, 1]`, near
//! plane at `z = 0`, far plane at `z = w`. Fragments use a strict
//! `depth < stored` test, so equal depths keep the fragment drawn first and
//! scene traversal order is the deterministic tie-breaker.
//!
//! Rendering is single-threaded and deterministic: no wall clock, no
//! randomness, no hash-map iteration order, strict depth comparison, and stable
//! scene traversal order.
//!
//! # Current limits
//!
//! - Only PNG images are decoded. JPEG, WebP, KTX2, and compressed textures
//!   fall back to the material factors with a report warning.
//! - Base color, metallic-roughness, normal, occlusion, and emissive maps are
//!   supported. Other glTF material extensions are not.
//! - Normal-map tangents are built per triangle from world positions and the
//!   normal-map UV set; authored `TANGENT` attributes are not imported.
//! - Punctual lights are capped at [`MAX_SCENE_LIGHTS`]; lights beyond the
//!   budget are reported as ignored.
//! - Morph targets are not evaluated (the importer does not retain their
//!   geometry); sampled morph weights are data only.
//! - Points and line primitives are skipped with a report warning.
//! - Alpha-blended geometry is drawn in scene traversal order with depth
//!   testing but no depth writes; overlapping transparent triangles are not
//!   sorted per object.
//! - Shared triangle edges may be covered by both adjacent triangles because
//!   no top-left fill rule is applied; this only affects coincident blended
//!   geometry.
//! - Skeletal animation is not evaluated by [`render_scene`]. Use
//!   [`render_animated_scene`] to apply an explicit
//!   [`AnimationPlayback`] before rendering.
//! - glTF has no node visibility flag. Use [`RenderOptions::hidden_nodes`] to
//!   hide a node and its subtree.

pub(crate) mod error;
mod raster;
mod shading;
pub(crate) mod skin;

pub use error::{RenderError, RenderErrorCode};
pub use raster::{Fragment, Framebuffer, MAX_FRAME_PIXELS, RasterOutcome, RasterVertex};
pub use shading::{DirectionalLight, Lighting};

use ninocut_core::{Color, Vec2, Vec3};
use serde::Serialize;

use crate::animation::{AnimationPlayback, apply_playback};
use crate::camera::ViewCamera;
use crate::math::{Mat4, Vec3Ext};
use crate::model::{LightKind, Primitive, PrimitiveMode, Scene3D, TextureRef};
use crate::texture::{
    DecodedImage, ImageSampler, TextureColorSpace, decode_image_with_color_space,
};

use raster::rasterize;
use shading::{
    FragmentTextures, PreparedMaterial, ResolvedLight, TangentFrame, TextureBinding,
};

/// Maximum number of scene lights evaluated by one render.
///
/// Lights are collected in deterministic scene traversal order; any additional
/// lights are counted in [`RenderReport::ignored_lights`].
pub const MAX_SCENE_LIGHTS: usize = 8;

/// Back-face culling policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CullMode {
    /// Cull triangles whose winding faces away from the camera. Materials with
    /// `doubleSided: true` still draw both sides.
    #[default]
    Back,
    /// Draw both sides and flip the normal on back faces.
    None,
}

/// Options for one CPU render.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderOptions {
    pub width: u32,
    pub height: u32,
    /// Straight-alpha background in linear space.
    pub background: Color,
    pub cull: CullMode,
    pub lighting: Lighting,
    /// Nodes excluded from rendering together with their subtrees.
    pub hidden_nodes: Vec<usize>,
}

impl RenderOptions {
    #[must_use]
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            background: Color::TRANSPARENT,
            cull: CullMode::Back,
            lighting: Lighting::default(),
            hidden_nodes: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_background(mut self, background: Color) -> Self {
        self.background = background;
        self
    }

    #[must_use]
    pub fn with_cull(mut self, cull: CullMode) -> Self {
        self.cull = cull;
        self
    }

    #[must_use]
    pub fn with_lighting(mut self, lighting: Lighting) -> Self {
        self.lighting = lighting;
        self
    }

    #[must_use]
    pub fn hide_node(mut self, node: usize) -> Self {
        self.hidden_nodes.push(node);
        self
    }
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self::new(640, 480)
    }
}

/// A deterministic, machine-readable render note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RenderDiagnostic {
    pub code: String,
    pub message: String,
}

/// Counters and diagnostics for one render.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RenderReport {
    pub width: u32,
    pub height: u32,
    pub nodes_visited: usize,
    pub mesh_instances: usize,
    pub primitives_drawn: usize,
    pub triangles_submitted: usize,
    pub triangles_clipped: usize,
    pub triangles_culled: usize,
    pub triangles_degenerate: usize,
    pub triangles_rasterized: usize,
    pub fragments_written: usize,
    pub directional_lights: usize,
    pub point_lights: usize,
    pub spot_lights: usize,
    pub ignored_lights: usize,
    pub warnings: Vec<RenderDiagnostic>,
}

/// A rendered frame and its report.
#[derive(Debug, Clone)]
pub struct RenderOutput {
    pub frame: ninocut_render::Frame,
    pub report: RenderReport,
}

impl RenderOutput {
    #[must_use]
    pub fn into_frame(self) -> ninocut_render::Frame {
        self.frame
    }
}

/// Render a scene and return only the frame.
pub fn render_frame(
    scene: &Scene3D,
    camera: &ViewCamera,
    options: &RenderOptions,
) -> Result<ninocut_render::Frame, RenderError> {
    render_scene(scene, camera, options).map(RenderOutput::into_frame)
}

/// Render a scene with the CPU rasterizer.
pub fn render_scene(
    scene: &Scene3D,
    camera: &ViewCamera,
    options: &RenderOptions,
) -> Result<RenderOutput, RenderError> {
    camera.validate()?;
    if options.width == 0 || options.height == 0 {
        return Err(RenderError::new(
            RenderErrorCode::InvalidDimensions,
            "render width and height must be positive",
        ));
    }
    let aspect = options.width as f32 / options.height as f32;
    let view_projection = camera.view_projection(aspect);

    let mut warnings = Warnings::default();
    let mut report = RenderReport {
        width: options.width,
        height: options.height,
        ..RenderReport::default()
    };

    let instances = collect_instances(scene, options, &mut report)?;
    let images = prepare_images(scene, &mut warnings);
    let materials = prepare_materials(scene, &images, &mut warnings)?;
    let (lights, ignored_lights) =
        resolve_lights(scene, &instances, &options.lighting, &mut warnings);
    for light in &lights {
        match light {
            ResolvedLight::Directional { .. } => report.directional_lights += 1,
            ResolvedLight::Point { .. } => report.point_lights += 1,
            ResolvedLight::Spot { .. } => report.spot_lights += 1,
        }
    }
    report.ignored_lights = ignored_lights;

    let mut framebuffer = Framebuffer::new(options.width, options.height, options.background)?;

    for instance in &instances {
        let node = &scene.nodes[instance.node];
        let Some(mesh_index) = node.mesh else {
            continue;
        };
        let mesh = scene.meshes.get(mesh_index).ok_or_else(|| {
            RenderError::new(
                RenderErrorCode::InvalidScene,
                format!("node {} references missing mesh {mesh_index}", instance.node),
            )
        })?;
        let joint_matrices = match node.skin {
            Some(skin_index) => Some(skin::joint_matrices(scene, skin_index)?),
            None => None,
        };
        report.mesh_instances += 1;

        for primitive in &mesh.primitives {
            report.primitives_drawn += 1;
            draw_primitive(
                primitive,
                instance.world,
                joint_matrices.as_deref(),
                &materials,
                &images,
                &lights,
                camera,
                view_projection,
                options,
                &mut framebuffer,
                &mut report,
                &mut warnings,
            )?;
        }
    }

    report.warnings = warnings.into_items();
    let frame = framebuffer.into_frame()?;
    Ok(RenderOutput { frame, report })
}

/// Render a scene after applying an optional animation playback.
///
/// With `None`, this is identical to [`render_scene`]. Animation errors are
/// surfaced as [`RenderErrorCode::InvalidAnimation`].
pub fn render_animated_scene(
    scene: &Scene3D,
    camera: &ViewCamera,
    options: &RenderOptions,
    playback: Option<&AnimationPlayback>,
) -> Result<RenderOutput, RenderError> {
    match playback {
        Some(playback) => {
            let animated = apply_playback(scene, playback).map_err(|error| {
                RenderError::new(RenderErrorCode::InvalidAnimation, error.to_string())
            })?;
            render_scene(&animated, camera, options)
        }
        None => render_scene(scene, camera, options),
    }
}

/// Render a scene with an optional animation playback and return only the frame.
pub fn render_animated_frame(
    scene: &Scene3D,
    camera: &ViewCamera,
    options: &RenderOptions,
    playback: Option<&AnimationPlayback>,
) -> Result<ninocut_render::Frame, RenderError> {
    render_animated_scene(scene, camera, options, playback).map(RenderOutput::into_frame)
}

fn draw_primitive(
    primitive: &Primitive,
    world: Mat4,
    joint_matrices: Option<&[Mat4]>,
    materials: &[PreparedMaterial],
    images: &PreparedImages,
    lights: &[ResolvedLight],
    camera: &ViewCamera,
    view_projection: Mat4,
    options: &RenderOptions,
    framebuffer: &mut Framebuffer,
    report: &mut RenderReport,
    warnings: &mut Warnings,
) -> Result<(), RenderError> {
    let material_index = primitive.material;
    let material = match material_index {
        Some(index) => *materials.get(index).ok_or_else(|| {
            RenderError::new(
                RenderErrorCode::InvalidMaterial,
                format!("primitive references missing material {index}"),
            )
        })?,
        None => PreparedMaterial::default_material(),
    };
    let triangles = triangle_indices(primitive, warnings);
    if triangles.is_empty() {
        return Ok(());
    }

    let uv_set = material
        .base_color_texture
        .map_or(0, |binding| binding.tex_coord);
    let normal_uv_set = material
        .normal_texture
        .map_or(0, |binding| binding.tex_coord);
    let vertices = prepare_vertices(
        primitive,
        world,
        joint_matrices,
        uv_set,
        material.base_color_texture.is_some(),
        normal_uv_set,
        material.normal_texture.is_some(),
        warnings,
    )?;
    for triangle in triangles {
        report.triangles_submitted += 1;
        let mut corners = [PreparedVertex::default(); 3];
        let mut valid = true;
        for (corner, index) in corners.iter_mut().zip(triangle) {
            let Some(vertex) = vertices.get(index as usize) else {
                valid = false;
                break;
            };
            *corner = *vertex;
        }
        if !valid {
            warnings.push(
                "invalid_index",
                format!("primitive index points outside its {} vertices", primitive.positions.len()),
            );
            report.triangles_degenerate += 1;
            continue;
        }

        let face_normal = corner_normal(&corners);
        let tangent_frame = tangent_frame(&corners);
        for corner in &mut corners {
            if corner.normal.length() <= 1.0e-8 {
                corner.normal = face_normal;
            }
            corner.normal = corner.normal.normalize_or(Vec3::ZERO);
        }
        if corners.iter().all(|corner| corner.normal.length() <= 1.0e-8) {
            warnings.push(
                "degenerate_triangle",
                "triangle has no usable geometric normal".to_string(),
            );
            report.triangles_degenerate += 1;
            continue;
        }

        let mut polygon = [ClipVertex::EMPTY; 3];
        for (slot, corner) in polygon.iter_mut().zip(corners) {
            let clip = view_projection.transform_homogeneous([
                corner.world.x,
                corner.world.y,
                corner.world.z,
                1.0,
            ]);
            if !clip.iter().all(|value| value.is_finite()) {
                valid = false;
                break;
            }
            *slot = ClipVertex {
                clip,
                world: corner.world,
                normal: corner.normal,
                uv: corner.uv,
                uv_normal: corner.uv_normal,
            };
        }
        if !valid {
            report.triangles_degenerate += 1;
            continue;
        }

        let needs_near = polygon.iter().any(|vertex| vertex.clip[2] < 0.0);
        let needs_far = polygon
            .iter()
            .any(|vertex| vertex.clip[3] - vertex.clip[2] < 0.0);

        let mut near_buffer = [ClipVertex::EMPTY; CLIP_CAPACITY];
        let mut far_buffer = [ClipVertex::EMPTY; CLIP_CAPACITY];
        let mut clipped = &polygon[..];
        let mut count = 3;
        if needs_near {
            count = clip_polygon(clipped, ClipPlane::Near, &mut near_buffer);
            clipped = &near_buffer[..count];
        }
        if needs_far {
            let input = clipped;
            count = clip_polygon(input, ClipPlane::Far, &mut far_buffer);
            clipped = &far_buffer[..count];
        }
        if count < 3 {
            report.triangles_culled += 1;
            continue;
        }
        if needs_near || needs_far {
            report.triangles_clipped += 1;
        }

        let mut projected = [RasterVertex::ZERO; CLIP_CAPACITY];
        let mut projected_count = 0;
        let mut projection_failed = false;
        for vertex in clipped {
            match project_vertex(vertex, options.width, options.height) {
                Some(projected_vertex) => {
                    projected[projected_count] = projected_vertex;
                    projected_count += 1;
                }
                None => {
                    projection_failed = true;
                    break;
                }
            }
        }
        if projection_failed {
            report.triangles_degenerate += 1;
            continue;
        }

        let cull = if material.double_sided {
            CullMode::None
        } else {
            options.cull
        };
        let cutoff = material.alpha_cutoff;
        let lighting = options.lighting;
        let eye = camera.eye;
        let mut drew_any = false;

        for index in 1..projected_count.saturating_sub(1) {
            let triangle = [projected[0], projected[index], projected[index + 1]];
            let textures = FragmentTextures {
                base_color: images.texture(material.base_color_texture),
                metallic_roughness: images.texture(material.metallic_roughness_texture),
                normal: images.texture(material.normal_texture),
                occlusion: images.texture(material.occlusion_texture),
                emissive: images.texture(material.emissive_texture),
            };
            let outcome = rasterize(
                framebuffer,
                triangle,
                cull,
                material.alpha_mode,
                cutoff,
                |fragment| {
                    shading::shade(
                        &material,
                        textures,
                        tangent_frame,
                        &fragment,
                        eye,
                        &lighting,
                        lights,
                    )
                },
            );
            match outcome {
                RasterOutcome::Drawn { pixels } => {
                    drew_any = true;
                    report.fragments_written += pixels;
                }
                RasterOutcome::Culled => {}
                RasterOutcome::Degenerate => {
                    report.triangles_degenerate += 1;
                }
            }
        }
        if drew_any {
            report.triangles_rasterized += 1;
        } else {
            report.triangles_culled += 1;
        }
    }

    Ok(())
}

fn corner_normal(corners: &[PreparedVertex; 3]) -> Vec3 {
    let edge_a = corners[1].world.sub(corners[0].world);
    let edge_b = corners[2].world.sub(corners[0].world);
    edge_a.cross(edge_b).normalize_or(Vec3::ZERO)
}

/// Build a triangle's world-space tangent frame from positions and normal-map
/// UVs. Degenerate UVs produce a zero frame, which the shader turns into a
/// deterministic basis from the geometric normal.
fn tangent_frame(corners: &[PreparedVertex; 3]) -> TangentFrame {
    let edge_a = corners[1].world.sub(corners[0].world);
    let edge_b = corners[2].world.sub(corners[0].world);
    let uv_a = Vec2::new(
        corners[1].uv_normal.x - corners[0].uv_normal.x,
        corners[1].uv_normal.y - corners[0].uv_normal.y,
    );
    let uv_b = Vec2::new(
        corners[2].uv_normal.x - corners[0].uv_normal.x,
        corners[2].uv_normal.y - corners[0].uv_normal.y,
    );
    let determinant = uv_a.x * uv_b.y - uv_b.x * uv_a.y;
    if !determinant.is_finite() || determinant.abs() <= 1.0e-12 {
        return TangentFrame::ZERO;
    }
    let inverse = determinant.recip();
    let tangent = Vec3::new(
        (edge_a.x * uv_b.y - edge_b.x * uv_a.y) * inverse,
        (edge_a.y * uv_b.y - edge_b.y * uv_a.y) * inverse,
        (edge_a.z * uv_b.y - edge_b.z * uv_a.y) * inverse,
    );
    let bitangent = Vec3::new(
        (edge_b.x * uv_a.x - edge_a.x * uv_b.x) * inverse,
        (edge_b.y * uv_a.x - edge_a.y * uv_b.x) * inverse,
        (edge_b.z * uv_a.x - edge_a.z * uv_b.x) * inverse,
    );
    if tangent.length() <= 1.0e-8
        || bitangent.length() <= 1.0e-8
        || !tangent.is_finite()
        || !bitangent.is_finite()
    {
        return TangentFrame::ZERO;
    }
    TangentFrame { tangent, bitangent }
}

#[derive(Debug, Clone, Copy, Default)]
struct PreparedVertex {
    world: Vec3,
    normal: Vec3,
    uv: Vec2,
    uv_normal: Vec2,
}

fn prepare_vertices(
    primitive: &Primitive,
    world: Mat4,
    joint_matrices: Option<&[Mat4]>,
    uv_set: u32,
    texture_mapped: bool,
    normal_uv_set: u32,
    normal_mapped: bool,
    warnings: &mut Warnings,
) -> Result<Vec<PreparedVertex>, RenderError> {
    let node_normal = world.normal_matrix();
    let tex_coords = primitive.tex_coords.get(uv_set as usize);
    if texture_mapped && tex_coords.is_none() {
        warnings.push(
            "missing_uv_set",
            format!("material requests TEXCOORD_{uv_set} but the primitive has no such set"),
        );
    }
    let normal_tex_coords = primitive.tex_coords.get(normal_uv_set as usize);
    if normal_mapped && normal_tex_coords.is_none() {
        warnings.push(
            "missing_normal_uv_set",
            format!(
                "normal map requests TEXCOORD_{normal_uv_set} but the primitive has no such set"
            ),
        );
    }

    let mut vertices = Vec::with_capacity(primitive.positions.len());
    for index in 0..primitive.positions.len() {
        let position = primitive.positions[index];
        if !position.is_finite() {
            return Err(RenderError::new(
                RenderErrorCode::InvalidScene,
                format!("vertex {index} has a non-finite position"),
            ));
        }
        let source_normal = primitive.normals.get(index).copied().unwrap_or(Vec3::ZERO);

        let (world_position, normal) = match joint_matrices {
            Some(matrices) => {
                let joints = primitive.joints_0.as_ref().and_then(|set| set.get(index));
                let weights = primitive.weights_0.as_ref().and_then(|set| set.get(index));
                match (joints, weights) {
                    (Some(joints), Some(weights)) => {
                        match skin::blend_joint_matrix(*joints, *weights, matrices)? {
                            Some(matrix) => {
                                let position = matrix.transform_point(position);
                                let normal = matrix
                                    .normal_matrix()
                                    .map(|normal_matrix| {
                                        normal_matrix.transform_vector(source_normal)
                                    })
                                    .unwrap_or(Vec3::ZERO);
                                (position, normal)
                            }
                            None => {
                                (world.transform_point(position), transform_normal(node_normal, source_normal))
                            }
                        }
                    }
                    _ => {
                        warnings.push(
                            "missing_skin_attributes",
                            "skinned primitive lacks JOINTS_0 or WEIGHTS_0 for some vertices"
                                .to_string(),
                        );
                        (world.transform_point(position), transform_normal(node_normal, source_normal))
                    }
                }
            }
            None => (
                world.transform_point(position),
                transform_normal(node_normal, source_normal),
            ),
        };

        let uv = tex_coords
            .and_then(|set| set.get(index))
            .copied()
            .unwrap_or(Vec2::ZERO);
        let uv_normal = normal_tex_coords
            .and_then(|set| set.get(index))
            .copied()
            .unwrap_or(uv);
        vertices.push(PreparedVertex {
            world: world_position,
            normal: normal.normalize_or(Vec3::ZERO),
            uv,
            uv_normal,
        });
    }
    Ok(vertices)
}

fn transform_normal(normal_matrix: Option<Mat4>, normal: Vec3) -> Vec3 {
    normal_matrix
        .map(|matrix| matrix.transform_vector(normal))
        .unwrap_or(Vec3::ZERO)
}

fn triangle_indices(primitive: &Primitive, warnings: &mut Warnings) -> Vec<[u32; 3]> {
    let indices = &primitive.indices;
    let mut triangles = Vec::new();
    match primitive.mode {
        PrimitiveMode::Triangles => {
            for chunk in indices.chunks_exact(3) {
                triangles.push([chunk[0], chunk[1], chunk[2]]);
            }
            if indices.len() % 3 != 0 {
                warnings.push(
                    "incomplete_primitive_data",
                    format!(
                        "triangle primitive has {} indices, which is not a multiple of 3",
                        indices.len()
                    ),
                );
            }
        }
        PrimitiveMode::TriangleStrip => {
            if indices.len() < 3 {
                return triangles;
            }
            for start in 0..indices.len() - 2 {
                if start % 2 == 0 {
                    triangles.push([indices[start], indices[start + 1], indices[start + 2]]);
                } else {
                    triangles.push([indices[start + 1], indices[start], indices[start + 2]]);
                }
            }
        }
        PrimitiveMode::TriangleFan => {
            if indices.len() < 3 {
                return triangles;
            }
            for start in 1..indices.len() - 1 {
                triangles.push([indices[0], indices[start], indices[start + 1]]);
            }
        }
        PrimitiveMode::Points
        | PrimitiveMode::Lines
        | PrimitiveMode::LineLoop
        | PrimitiveMode::LineStrip => {
            warnings.push(
                "unsupported_primitive_mode",
                format!("primitive mode {:?} is skipped by the CPU renderer", primitive.mode),
            );
            return triangles;
        }
    }
    triangles
}

// ---------------------------------------------------------------------------
// Clipping and projection
// ---------------------------------------------------------------------------

const CLIP_CAPACITY: usize = 8;

#[derive(Debug, Clone, Copy)]
struct ClipVertex {
    clip: [f32; 4],
    world: Vec3,
    normal: Vec3,
    uv: Vec2,
    uv_normal: Vec2,
}

impl ClipVertex {
    const EMPTY: Self = Self {
        clip: [0.0; 4],
        world: Vec3::ZERO,
        normal: Vec3::ZERO,
        uv: Vec2::ZERO,
        uv_normal: Vec2::ZERO,
    };
}

impl RasterVertex {
    const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        depth: 0.0,
        inv_w: 1.0,
        world: Vec3::ZERO,
        normal: Vec3::ZERO,
        uv: Vec2::ZERO,
        uv_normal: Vec2::ZERO,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClipPlane {
    Near,
    Far,
}

fn clip_distance(vertex: &ClipVertex, plane: ClipPlane) -> f32 {
    match plane {
        ClipPlane::Near => vertex.clip[2],
        ClipPlane::Far => vertex.clip[3] - vertex.clip[2],
    }
}

fn clip_polygon(input: &[ClipVertex], plane: ClipPlane, output: &mut [ClipVertex]) -> usize {
    if input.is_empty() || output.is_empty() {
        return 0;
    }
    let mut count = 0;
    for index in 0..input.len() {
        let current = input[index];
        let next = input[(index + 1) % input.len()];
        let current_distance = clip_distance(&current, plane);
        let next_distance = clip_distance(&next, plane);
        let current_inside = current_distance >= 0.0;
        let next_inside = next_distance >= 0.0;

        if current_inside {
            if count >= output.len() {
                return count;
            }
            output[count] = current;
            count += 1;
        }
        if current_inside != next_inside {
            let denominator = current_distance - next_distance;
            if denominator.abs() > 1.0e-12 {
                let factor = current_distance / denominator;
                if count >= output.len() {
                    return count;
                }
                output[count] = interpolate_vertex(current, next, factor);
                count += 1;
            }
        }
    }
    count
}

fn interpolate_vertex(a: ClipVertex, b: ClipVertex, factor: f32) -> ClipVertex {
    let lerp = |start: f32, end: f32| start + (end - start) * factor;
    ClipVertex {
        clip: [
            lerp(a.clip[0], b.clip[0]),
            lerp(a.clip[1], b.clip[1]),
            lerp(a.clip[2], b.clip[2]),
            lerp(a.clip[3], b.clip[3]),
        ],
        world: Vec3::new(
            lerp(a.world.x, b.world.x),
            lerp(a.world.y, b.world.y),
            lerp(a.world.z, b.world.z),
        ),
        normal: Vec3::new(
            lerp(a.normal.x, b.normal.x),
            lerp(a.normal.y, b.normal.y),
            lerp(a.normal.z, b.normal.z),
        ),
        uv: Vec2::new(lerp(a.uv.x, b.uv.x), lerp(a.uv.y, b.uv.y)),
        uv_normal: Vec2::new(
            lerp(a.uv_normal.x, b.uv_normal.x),
            lerp(a.uv_normal.y, b.uv_normal.y),
        ),
    }
}

fn project_vertex(vertex: &ClipVertex, width: u32, height: u32) -> Option<RasterVertex> {
    let w = vertex.clip[3];
    if !w.is_finite() || w <= 1.0e-6 {
        return None;
    }
    let inverse_w = w.recip();
    let ndc_x = vertex.clip[0] * inverse_w;
    let ndc_y = vertex.clip[1] * inverse_w;
    let depth = vertex.clip[2] * inverse_w;
    if !ndc_x.is_finite() || !ndc_y.is_finite() || !depth.is_finite() {
        return None;
    }
    Some(RasterVertex {
        x: (ndc_x * 0.5 + 0.5) * width as f32,
        y: (0.5 - ndc_y * 0.5) * height as f32,
        depth,
        inv_w: inverse_w,
        world: vertex.world,
        normal: vertex.normal,
        uv: vertex.uv,
        uv_normal: vertex.uv_normal,
    })
}

// ---------------------------------------------------------------------------
// Scene traversal
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct Instance {
    node: usize,
    world: Mat4,
}

fn collect_instances(
    scene: &Scene3D,
    options: &RenderOptions,
    report: &mut RenderReport,
) -> Result<Vec<Instance>, RenderError> {
    let roots = selection_roots(scene)?;
    let mut stack: Vec<(usize, Mat4, usize)> = Vec::new();
    for root in roots.iter().rev().copied() {
        stack.push((root, Mat4::identity(), 0));
    }

    let mut instances = Vec::new();
    let mut steps = 0usize;
    let limit = scene.nodes.len().saturating_add(1);
    while let Some((index, parent_world, depth)) = stack.pop() {
        steps += 1;
        if depth > limit || steps > limit.saturating_mul(4) {
            return Err(RenderError::new(
                RenderErrorCode::InvalidHierarchy,
                format!("node hierarchy does not terminate at node {index}"),
            ));
        }
        let Some(node) = scene.nodes.get(index) else {
            return Err(RenderError::new(
                RenderErrorCode::InvalidHierarchy,
                format!("hierarchy references missing node {index}"),
            ));
        };
        report.nodes_visited += 1;
        let world = parent_world.mul(node.local_transform.to_matrix());
        if options.hidden_nodes.contains(&index) {
            continue;
        }
        instances.push(Instance { node: index, world });
        for child in node.children.iter().rev().copied() {
            stack.push((child, world, depth + 1));
        }
    }

    Ok(instances)
}

fn selection_roots(scene: &Scene3D) -> Result<Vec<usize>, RenderError> {
    if let Some(default) = scene.default_scene {
        let selected = scene.scenes.get(default).ok_or_else(|| {
            RenderError::new(
                RenderErrorCode::InvalidScene,
                format!("default scene {default} is out of range"),
            )
        })?;
        return Ok(selected.nodes.clone());
    }
    if let Some(first) = scene.scenes.first() {
        return Ok(first.nodes.clone());
    }
    Ok(scene
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| node.parent.is_none())
        .map(|(index, _)| index)
        .collect())
}

// ---------------------------------------------------------------------------
// Materials, textures, and lights
// ---------------------------------------------------------------------------

struct PreparedImages {
    srgb: Vec<Option<DecodedImage>>,
    linear: Vec<Option<DecodedImage>>,
}

impl PreparedImages {
    fn table(&self, space: TextureColorSpace) -> &[Option<DecodedImage>] {
        match space {
            TextureColorSpace::Srgb => &self.srgb,
            TextureColorSpace::Linear => &self.linear,
        }
    }

    fn texture(
        &self,
        binding: Option<TextureBinding>,
    ) -> Option<(&DecodedImage, ImageSampler)> {
        let binding = binding?;
        self.table(binding.color_space)
            .get(binding.image)
            .and_then(Option::as_ref)
            .map(|image| (image, binding.sampler))
    }
}

fn request_image(
    scene: &Scene3D,
    reference: Option<TextureRef>,
    space: TextureColorSpace,
    requests: &mut Vec<(usize, TextureColorSpace)>,
) {
    let Some(reference) = reference else {
        return;
    };
    let Some(source) = scene
        .textures
        .get(reference.texture)
        .and_then(|texture| texture.source)
    else {
        return;
    };
    if !requests.contains(&(source, space)) {
        requests.push((source, space));
    }
}

fn prepare_images(scene: &Scene3D, warnings: &mut Warnings) -> PreparedImages {
    let mut requests: Vec<(usize, TextureColorSpace)> = Vec::new();
    for material in &scene.materials {
        request_image(
            scene,
            material.base_color_texture,
            TextureColorSpace::Srgb,
            &mut requests,
        );
        request_image(
            scene,
            material.metallic_roughness_texture,
            TextureColorSpace::Linear,
            &mut requests,
        );
        request_image(
            scene,
            material.normal_texture,
            TextureColorSpace::Linear,
            &mut requests,
        );
        request_image(
            scene,
            material.occlusion_texture,
            TextureColorSpace::Linear,
            &mut requests,
        );
        request_image(
            scene,
            material.emissive_texture,
            TextureColorSpace::Srgb,
            &mut requests,
        );
    }

    let mut srgb: Vec<Option<DecodedImage>> = Vec::new();
    let mut linear: Vec<Option<DecodedImage>> = Vec::new();
    srgb.resize_with(scene.images.len(), || None);
    linear.resize_with(scene.images.len(), || None);

    for (image_index, space) in requests {
        let Some(image) = scene.images.get(image_index) else {
            warnings.push(
                "texture_unavailable",
                format!("material references missing image {image_index}"),
            );
            continue;
        };
        match decode_image_with_color_space(image, space) {
            Ok(decoded) => {
                let table = match space {
                    TextureColorSpace::Srgb => &mut srgb,
                    TextureColorSpace::Linear => &mut linear,
                };
                if let Some(slot) = table.get_mut(image_index) {
                    *slot = Some(decoded);
                }
            }
            Err(error) => warnings.push(
                "texture_decode_failed",
                format!("image {image_index} as {space:?} cannot be used: {error}"),
            ),
        }
    }

    PreparedImages { srgb, linear }
}

fn prepare_materials(
    scene: &Scene3D,
    images: &PreparedImages,
    warnings: &mut Warnings,
) -> Result<Vec<PreparedMaterial>, RenderError> {
    let mut prepared = Vec::with_capacity(scene.materials.len());
    for (index, material) in scene.materials.iter().enumerate() {
        let base_color = validate_color(
            material.base_color_factor[0],
            material.base_color_factor[1],
            material.base_color_factor[2],
            material.base_color_factor[3],
            index,
        )?;
        let emissive = if material.emissive_factor.is_finite() {
            material.emissive_factor
        } else {
            warnings.push(
                "invalid_material_value",
                format!("material {index} has a non-finite emissive factor; using zero"),
            );
            Vec3::ZERO
        };

        let base_color_texture = bind_texture(
            scene,
            images,
            material.base_color_texture,
            TextureColorSpace::Srgb,
            warnings,
        );
        if material.base_color_texture.is_some() && base_color_texture.is_none() {
            warnings.push(
                "texture_unavailable",
                format!("material {index} base-color texture is not available; the factor is used"),
            );
        }
        let metallic_roughness_texture = bind_texture(
            scene,
            images,
            material.metallic_roughness_texture,
            TextureColorSpace::Linear,
            warnings,
        );
        let normal_texture = bind_texture(
            scene,
            images,
            material.normal_texture,
            TextureColorSpace::Linear,
            warnings,
        );
        let occlusion_texture = bind_texture(
            scene,
            images,
            material.occlusion_texture,
            TextureColorSpace::Linear,
            warnings,
        );
        let emissive_texture = bind_texture(
            scene,
            images,
            material.emissive_texture,
            TextureColorSpace::Srgb,
            warnings,
        );

        let normal_scale = material.normal_texture.map_or(1.0, |reference| {
            reference.scale.filter(|scale| scale.is_finite()).unwrap_or(1.0)
        });
        let occlusion_strength = material.occlusion_texture.map_or(1.0, |reference| {
            reference
                .strength
                .filter(|strength| strength.is_finite())
                .unwrap_or(1.0)
        });

        let base_uv = base_color_texture.map_or(0, |binding| binding.tex_coord);
        for (label, binding) in [
            ("metallic-roughness", metallic_roughness_texture),
            ("occlusion", occlusion_texture),
            ("emissive", emissive_texture),
        ] {
            if let Some(binding) = binding {
                if binding.tex_coord != base_uv {
                    warnings.push(
                        "unsupported_texture_uv_set",
                        format!(
                            "material {index} {label} map uses TEXCOORD_{} but the renderer samples it with the base-color UV set TEXCOORD_{base_uv}",
                            binding.tex_coord
                        ),
                    );
                }
            }
        }

        prepared.push(PreparedMaterial {
            base_color,
            metallic: clamp_factor(material.metallic_factor),
            roughness: clamp_factor(material.roughness_factor),
            emissive,
            alpha_mode: material.alpha_mode,
            alpha_cutoff: material.alpha_cutoff.unwrap_or(0.5).clamp(0.0, 1.0),
            double_sided: material.double_sided,
            base_color_texture,
            metallic_roughness_texture,
            normal_texture,
            normal_scale,
            occlusion_texture,
            occlusion_strength,
            emissive_texture,
        });
    }
    Ok(prepared)
}

fn validate_color(
    r: f32,
    g: f32,
    b: f32,
    a: f32,
    material: usize,
) -> Result<Color, RenderError> {
    if ![r, g, b, a].iter().all(|value| value.is_finite()) {
        return Err(RenderError::new(
            RenderErrorCode::InvalidMaterial,
            format!("material {material} has a non-finite base color factor"),
        ));
    }
    Ok(Color::new(
        r.clamp(0.0, 1.0),
        g.clamp(0.0, 1.0),
        b.clamp(0.0, 1.0),
        a.clamp(0.0, 1.0),
    ))
}

fn clamp_factor(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn bind_texture(
    scene: &Scene3D,
    images: &PreparedImages,
    reference: Option<TextureRef>,
    color_space: TextureColorSpace,
    warnings: &mut Warnings,
) -> Option<TextureBinding> {
    let reference = reference?;
    let Some(texture) = scene.textures.get(reference.texture) else {
        warnings.push(
            "texture_unavailable",
            format!("material references missing texture {}", reference.texture),
        );
        return None;
    };
    let Some(source) = texture.source else {
        warnings.push(
            "texture_unavailable",
            format!("texture {} has no image source", reference.texture),
        );
        return None;
    };
    if images
        .table(color_space)
        .get(source)
        .and_then(Option::as_ref)
        .is_none()
    {
        warnings.push(
            "texture_unavailable",
            format!(
                "texture {} has no decoded {color_space:?} image {source}",
                reference.texture
            ),
        );
        return None;
    }
    let sampler = texture
        .sampler
        .and_then(|index| scene.samplers.get(index))
        .map_or_else(PreparedMaterial::sampler_defaults, |sampler| ImageSampler {
            wrap_s: sampler.wrap_s,
            wrap_t: sampler.wrap_t,
            mag_filter: sampler.mag_filter.unwrap_or(crate::model::MagFilter::Linear),
        });
    Some(TextureBinding {
        image: source,
        sampler,
        tex_coord: reference.tex_coord,
        color_space,
    })
}

fn resolve_lights(
    scene: &Scene3D,
    instances: &[Instance],
    lighting: &Lighting,
    warnings: &mut Warnings,
) -> (Vec<ResolvedLight>, usize) {
    let mut lights = Vec::new();
    let mut ignored = 0usize;
    if lighting.use_scene_lights {
        let intensity_scale = lighting.intensity_scale.max(0.0);
        for instance in instances {
            let Some(light_index) = scene.nodes[instance.node].light else {
                continue;
            };
            let Some(light) = scene.lights.get(light_index) else {
                warnings.push(
                    "invalid_light",
                    format!("node {} references missing light {light_index}", instance.node),
                );
                continue;
            };
            if !light.color.is_finite() || !light.intensity.is_finite() {
                warnings.push(
                    "invalid_light",
                    format!("light {light_index} has non-finite color or intensity"),
                );
                continue;
            }
            let color = Vec3::new(
                light.color.x.max(0.0),
                light.color.y.max(0.0),
                light.color.z.max(0.0),
            );
            let intensity = light.intensity.max(0.0) * intensity_scale;
            let range = match light.range {
                Some(range) if !range.is_finite() || range <= 0.0 => {
                    warnings.push(
                        "invalid_light",
                        format!("light {light_index} has range {range}; the range is ignored"),
                    );
                    None
                }
                range => range,
            };

            let candidate = match light.kind {
                LightKind::Directional => {
                    let direction = instance
                        .world
                        .transform_vector(Vec3::new(0.0, 0.0, -1.0))
                        .normalize_or(Vec3::ZERO);
                    if direction.length() <= 1.0e-8 {
                        warnings.push(
                            "invalid_light",
                            format!("directional light {light_index} has a degenerate direction"),
                        );
                        None
                    } else {
                        Some(ResolvedLight::Directional {
                            direction,
                            color,
                            intensity,
                        })
                    }
                }
                LightKind::Point => Some(ResolvedLight::Point {
                    position: instance.world.transform_point(Vec3::ZERO),
                    range,
                    color,
                    intensity,
                }),
                LightKind::Spot {
                    inner_cone_angle,
                    outer_cone_angle,
                } => {
                    let direction = instance
                        .world
                        .transform_vector(Vec3::new(0.0, 0.0, -1.0))
                        .normalize_or(Vec3::ZERO);
                    if direction.length() <= 1.0e-8 {
                        warnings.push(
                            "invalid_light",
                            format!("spot light {light_index} has a degenerate direction"),
                        );
                        None
                    } else if !inner_cone_angle.is_finite()
                        || !outer_cone_angle.is_finite()
                        || inner_cone_angle < 0.0
                        || outer_cone_angle < inner_cone_angle
                        || outer_cone_angle > std::f32::consts::FRAC_PI_2
                    {
                        warnings.push(
                            "invalid_light",
                            format!(
                                "spot light {light_index} has invalid cones {inner_cone_angle} / {outer_cone_angle}"
                            ),
                        );
                        None
                    } else {
                        Some(ResolvedLight::Spot {
                            position: instance.world.transform_point(Vec3::ZERO),
                            direction,
                            range,
                            inner_cos: inner_cone_angle.cos(),
                            outer_cos: outer_cone_angle.cos(),
                            color,
                            intensity,
                        })
                    }
                }
            };

            if let Some(candidate) = candidate {
                if lights.len() >= MAX_SCENE_LIGHTS {
                    ignored += 1;
                    warnings.push(
                        "light_budget_exceeded",
                        format!(
                            "light {light_index} on node {} is ignored; the renderer evaluates at most {MAX_SCENE_LIGHTS} scene lights",
                            instance.node
                        ),
                    );
                } else {
                    lights.push(candidate);
                }
            }
        }
    }

    if lights.is_empty() {
        if let Some(key) = lighting.key_light {
            let direction = key.direction.normalize_or(Vec3::ZERO);
            if direction.length() <= 1.0e-8
                || !key.color.r.is_finite()
                || !key.color.g.is_finite()
                || !key.color.b.is_finite()
                || !key.intensity.is_finite()
            {
                warnings.push(
                    "invalid_light",
                    "fallback key light has a degenerate direction or non-finite values"
                        .to_string(),
                );
            } else {
                lights.push(ResolvedLight::Directional {
                    direction,
                    color: Vec3::new(
                        key.color.r.max(0.0),
                        key.color.g.max(0.0),
                        key.color.b.max(0.0),
                    ),
                    intensity: key.intensity.max(0.0),
                });
            }
        }
    }

    (lights, ignored)
}

#[derive(Debug, Default)]
struct Warnings {
    items: Vec<RenderDiagnostic>,
}

impl Warnings {
    fn push(&mut self, code: &str, message: String) {
        if self
            .items
            .iter()
            .any(|item| item.code == code && item.message == message)
        {
            return;
        }
        self.items.push(RenderDiagnostic {
            code: code.to_string(),
            message,
        });
    }

    fn into_items(self) -> Vec<RenderDiagnostic> {
        self.items
    }
}