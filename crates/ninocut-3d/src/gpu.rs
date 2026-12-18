//! Optional hardware-accelerated forward renderer for imported glTF scenes.
//!
//! [`GpuSceneRenderer`] creates a headless wgpu instance, adapter, device, and
//! queue (Vulkan is tried first, then DX12) and renders to an offscreen linear
//! `Rgba16Float` color texture with a `Depth32Float` depth buffer. The result
//! is converted to a [`ninocut_render::Frame`] with the same straight-alpha
//! sRGB convention as the CPU rasterizer, so callers can composite either
//! backend identically.
//!
//! The renderer needs no window, surface, compositor, or network access. It
//! never reads the wall clock and uses no random values. Draw order follows the
//! deterministic glTF scene traversal order. Node hierarchy transforms and
//! linear-blend skinning are evaluated on the CPU in that order and baked into
//! world-space vertex data; the GPU rasterizes and shades those triangles.
//!
//! # Supported on the GPU path
//!
//! The GPU forward renderer implements the same scene contract as the CPU
//! reference renderer in [`crate::render`]:
//!
//! - The selected glTF scene, node hierarchy, matrix/TRS transforms, and
//!   [`RenderOptions::hidden_nodes`] subtrees.
//! - Indexed and non-indexed triangles, triangle strips, and triangle fans,
//!   converted to triangle lists on the CPU side.
//! - Linear-blend skinning through the same joint-matrix evaluation as the CPU
//!   renderer.
//! - Perspective and orthographic [`ViewCamera`] values.
//! - Base-color, metallic-roughness, normal, occlusion, and emissive textures
//!   with the CPU sampler semantics (clamp/repeat/mirrored-repeat wrapping,
//!   nearest/linear magnification, base-level minification, sRGB color decode
//!   for base-color and emissive maps, linear data for normal,
//!   metallic-roughness, and occlusion maps).
//! - Factor and texture driven metallic-roughness shading, tangent-space
//!   normal mapping, ambient occlusion, emissive, and the CPU renderer's
//!   Blinn-Phong specular approximation.
//! - Ambient plus up to [`MAX_SCENE_LIGHTS`] directional, point, and spot
//!   lights with the CPU renderer's inverse-square range attenuation and spot
//!   cone falloff, including the fallback key light.
//! - Alpha modes (opaque, mask, blend), double-sided materials, back-face
//!   culling, the per-pixel depth buffer with strict `depth < stored` testing,
//!   and deterministic scene traversal order.
//! - Background color, including straight-alpha backgrounds, with the same
//!   premultiplied-linear blending and straight-alpha sRGB readback as the CPU
//!   framebuffer.
//! - Animation playback evaluated on the CPU at the exact frame time passed by
//!   the caller.
//!
//! # Not supported on the GPU path
//!
//! These are the same limitations as the CPU renderer rather than GPU-specific
//! skips:
//!
//! - Morph target geometry is not imported for either renderer; morph weights
//!   remain animation data only.
//! - Point and line primitives are skipped with the same
//!   `unsupported_primitive_mode` report warning.
//! - Unsupported or malformed images fall back to material factors with the
//!   same `texture_unavailable`/`texture_decode_failed` report warnings.
//! - Visibility counters: `fragments_written` and `triangles_rasterized`
//!   come from one hardware occlusion query per triangle draw (batched in
//!   query sets of at most `QUERY_SET_MAX_QUERIES`, chained across consecutive
//!   render passes that load/store the same color and depth targets). Native
//!   Vulkan/DX12 return sample counts; results are deterministic on a fixed
//!   adapter/driver but may differ from the CPU reference at rasterization
//!   boundaries. `triangles_clipped` is classified deterministically on the
//!   CPU with the same near/far polygon clipping test as the CPU reference.
//!   `triangles_culled` stays zero on the GPU path because CPU culling also
//!   depends on rasterization/depth/alpha visibility, so leaving it at its
//!   documented unavailable value avoids reporting a partial count. Submitted
//!   primitives, instances, triangles, light counts, degenerate triangles, and
//!   warnings are reported.
//!
//! Genuinely unsupported GPU resources (for example an image wider than the
//! adapter's 2D texture limit) return a typed [`RenderErrorCode::GpuRender`]
//! error instead of silently degrading the frame, so the engine's
//! `gpu_3d_fallback` warning is accurate.
//!
//! # Animation and camera selection
//!
//! The camera is an explicit [`ViewCamera`]; use [`ViewCamera::from_scene`] to
//! build one from a glTF camera node. Animation is explicit as well: pass
//! `AnimationPlayback::new(0, time)` to sample the first imported animation,
//! matching the CPU [`crate::render_animated_scene`] contract.
//!
//! # Determinism and parity scope
//!
//! Identical inputs produce identical bytes on the same device and driver.
//! Hardware rasterization is deterministic for a fixed pipeline state on one
//! adapter, but exact pixels are not guaranteed to match another vendor or
//! driver. The CPU rasterizer remains the cross-machine reference and the
//! fallback when a GPU device cannot be created or a GPU render fails.
//!
//! The shader mirrors the CPU shading and texture-sampling formulas, and the
//! linear `Rgba16Float` target preserves premultiplied-linear blending before
//! straight-alpha sRGB conversion. Opaque output is expected to match the CPU
//! reference within a tolerance of 2 code values per channel; alpha-blended
//! output may differ by up to 3 code values because of shader floating-point
//! differences and 16-bit float accumulation. Tests allow that tolerance
//! rather than requiring byte equality across backends.

use std::borrow::Cow;

use bytemuck::{Pod, Zeroable};
use ninocut_core::{Color, Vec2, Vec3};
use serde::Serialize;
use wgpu::util::DeviceExt;

use crate::animation::{AnimationPlayback, apply_playback};
use crate::camera::ViewCamera;
use crate::math::{Mat4, Vec3Ext};
use crate::model::{
    AlphaMode, LightKind, MagFilter, Primitive, PrimitiveMode, Scene3D, TextureRef, WrappingMode,
};
use crate::render::skin;
use crate::render::{
    CullMode, Lighting, MAX_FRAME_PIXELS, MAX_SCENE_LIGHTS, RenderDiagnostic, RenderError,
    RenderErrorCode, RenderOptions, RenderOutput, RenderReport,
};
use crate::texture::{
    DecodedImage, ImageSampler, TextureColorSpace, decode_image_with_color_space,
};

const MAX_GPU_LIGHTS: usize = MAX_SCENE_LIGHTS;
const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const SOURCE_TEXTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const BYTES_PER_PIXEL: u32 = 8;
const TEXTURE_BYTES_PER_PIXEL: u32 = 4;
const COPY_ALIGNMENT: u32 = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;

/// Machine-readable adapter identity of the device used for 3D rendering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GpuAdapterInfo {
    pub name: String,
    pub vendor: u32,
    pub device: u32,
    pub backend: String,
    pub device_type: String,
    pub driver: String,
    pub driver_info: String,
}

impl From<wgpu::AdapterInfo> for GpuAdapterInfo {
    fn from(info: wgpu::AdapterInfo) -> Self {
        Self {
            name: info.name,
            vendor: info.vendor,
            device: info.device,
            backend: format!("{:?}", info.backend),
            device_type: format!("{:?}", info.device_type),
            driver: info.driver,
            driver_info: info.driver_info,
        }
    }
}

/// Construction options for [`GpuSceneRenderer`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GpuSceneOptions {
    /// Refuse adapter and device creation even when a GPU is present.
    ///
    /// Callers use this to exercise the typed no-adapter path and to prove
    /// that their CPU fallback works. It never changes global state.
    pub force_disable: bool,
}

impl GpuSceneOptions {
    /// Options that always produce [`RenderErrorCode::GpuUnavailable`].
    #[must_use]
    pub const fn disabled() -> Self {
        Self { force_disable: true }
    }
}

async fn request_adapter_with_fallback(instance: &wgpu::Instance) -> Option<wgpu::Adapter> {
    if let Some(adapter) = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
        })
        .await
    {
        return Some(adapter);
    }
    instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: true,
        })
        .await
}

/// A GPU 3D renderer that owns one device and queue for repeated frames.
///
/// Construction prefers Vulkan and falls back to DX12. Rendering creates
/// per-frame textures and buffers; the pipelines and device are reused.
pub struct GpuSceneRenderer {
    _instance: wgpu::Instance,
    device: wgpu::Device,
    queue: wgpu::Queue,
    scene_layout: wgpu::BindGroupLayout,
    material_layout: wgpu::BindGroupLayout,
    _dummy_texture: wgpu::Texture,
    dummy_view: wgpu::TextureView,
    pipelines: Pipelines,
    adapter: GpuAdapterInfo,
}

impl GpuSceneRenderer {
    /// Create a renderer on the best available Vulkan or DX12 adapter.
    pub fn new() -> Result<Self, RenderError> {
        Self::new_with(GpuSceneOptions::default())
    }

    /// Create a renderer, or return a typed error when GPU use is disabled or
    /// unavailable.
    pub fn new_with(options: GpuSceneOptions) -> Result<Self, RenderError> {
        if options.force_disable {
            return Err(RenderError::new(
                RenderErrorCode::GpuUnavailable,
                "GPU 3D rendering is disabled by GpuSceneOptions::force_disable",
            ));
        }
        pollster::block_on(Self::new_async())
    }

    async fn new_async() -> Result<Self, RenderError> {
        let mut found_adapter = false;
        let mut device_error: Option<String> = None;

        let requested = std::env::var("NINOCUT_GPU_ADAPTER").ok();
        for backend in [wgpu::Backends::VULKAN, wgpu::Backends::DX12] {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: backend,
                ..Default::default()
            });
            let adapter = if let Some(requested) = requested.as_deref() {
                let index = requested.parse::<usize>().ok();
                instance
                    .enumerate_adapters(backend)
                    .into_iter()
                    .enumerate()
                    .find(|(position, adapter)| {
                        let info = adapter.get_info();
                        index == Some(*position)
                            || (!requested.is_empty()
                                && info.name.to_ascii_lowercase().contains(
                                    &requested.to_ascii_lowercase(),
                                ))
                    })
                    .map(|(_, adapter)| adapter)
            } else {
                request_adapter_with_fallback(&instance).await
            };
            let Some(adapter) = adapter else {
                continue;
            };
            found_adapter = true;
            let adapter_info = GpuAdapterInfo::from(adapter.get_info());
            match adapter
                .request_device(
                    &wgpu::DeviceDescriptor {
                        label: Some("ninocut 3d gpu device"),
                        required_features: wgpu::Features::empty(),
                        required_limits: adapter.limits(),
                    },
                    None,
                )
                .await
            {
                Ok((device, queue)) => {
                    return Self::from_device(instance, device, queue, adapter_info);
                }
                Err(error) => {
                    device_error = Some(format!("{}: {error}", adapter_info.name));
                }
            }
        }

        if found_adapter {
            Err(RenderError::new(
                RenderErrorCode::GpuDevice,
                format!(
                    "GPU device creation failed for every adapter: {}",
                    device_error.unwrap_or_else(|| "unknown device error".to_string())
                ),
            ))
        } else {
            Err(RenderError::new(
                RenderErrorCode::GpuUnavailable,
                "no Vulkan or DX12 GPU adapter is available for 3D rendering",
            ))
        }
    }

    fn from_device(
        instance: wgpu::Instance,
        device: wgpu::Device,
        queue: wgpu::Queue,
        adapter: GpuAdapterInfo,
    ) -> Result<Self, RenderError> {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ninocut 3d shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("scene3d.wgsl"))),
        });
        let scene_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ninocut 3d scene layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let material_entries = [
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            texture_layout_entry(1),
            texture_layout_entry(2),
            texture_layout_entry(3),
            texture_layout_entry(4),
            texture_layout_entry(5),
        ];
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ninocut 3d material layout"),
            entries: &material_entries,
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ninocut 3d pipeline layout"),
            bind_group_layouts: &[&scene_layout, &material_layout],
            push_constant_ranges: &[],
        });
        let pipelines = Pipelines {
            opaque_cull_back: create_pipeline(
                &device,
                &pipeline_layout,
                &shader,
                "ninocut 3d opaque cull-back pipeline",
                false,
                true,
            ),
            opaque_no_cull: create_pipeline(
                &device,
                &pipeline_layout,
                &shader,
                "ninocut 3d opaque two-sided pipeline",
                false,
                false,
            ),
            blend_cull_back: create_pipeline(
                &device,
                &pipeline_layout,
                &shader,
                "ninocut 3d blended cull-back pipeline",
                true,
                true,
            ),
            blend_no_cull: create_pipeline(
                &device,
                &pipeline_layout,
                &shader,
                "ninocut 3d blended two-sided pipeline",
                true,
                false,
            ),
        };

        let dummy_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ninocut 3d dummy texture"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SOURCE_TEXTURE_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::ImageCopyTexture {
                texture: &dummy_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[255u8, 255, 255, 255],
            wgpu::ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(TEXTURE_BYTES_PER_PIXEL),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let dummy_view = dummy_texture.create_view(&wgpu::TextureViewDescriptor::default());

        Ok(Self {
            _instance: instance,
            device,
            queue,
            scene_layout,
            material_layout,
            _dummy_texture: dummy_texture,
            dummy_view,
            pipelines,
            adapter,
        })
    }

    /// Stable adapter identity used by this renderer.
    #[must_use]
    pub fn adapter_info(&self) -> &GpuAdapterInfo {
        &self.adapter
    }

    /// Human-readable adapter name.
    #[must_use]
    pub fn adapter_name(&self) -> &str {
        &self.adapter.name
    }

    /// Render an imported scene, optionally after applying an animation
    /// playback.
    ///
    /// The optional playback is evaluated with [`apply_playback`] first, so the
    /// input scene is never mutated. Pass `AnimationPlayback::new(0, time)` to
    /// sample the first imported animation.
    pub fn render(
        &self,
        scene: &Scene3D,
        camera: &ViewCamera,
        options: &RenderOptions,
        playback: Option<&AnimationPlayback>,
    ) -> Result<RenderOutput, RenderError> {
        camera.validate()?;
        if options.width == 0 || options.height == 0 {
            return Err(RenderError::new(
                RenderErrorCode::InvalidDimensions,
                "render width and height must be positive",
            ));
        }
        let pixel_count = u64::from(options.width) * u64::from(options.height);
        if pixel_count > MAX_FRAME_PIXELS as u64 {
            return Err(RenderError::new(
                RenderErrorCode::InvalidDimensions,
                format!(
                    "frame {}x{} exceeds the {MAX_FRAME_PIXELS}-pixel renderer limit",
                    options.width, options.height
                ),
            ));
        }
        let limits = self.device.limits();
        if options.width > limits.max_texture_dimension_2d
            || options.height > limits.max_texture_dimension_2d
        {
            return Err(RenderError::new(
                RenderErrorCode::InvalidDimensions,
                format!(
                    "frame {}x{} exceeds the device 2D texture limit of {}",
                    options.width, options.height, limits.max_texture_dimension_2d
                ),
            ));
        }

        let aspect = options.width as f32 / options.height as f32;
        let view_projection = camera.view_projection(aspect);

        let animated;
        let scene = match playback {
            Some(playback) => {
                animated = apply_playback(scene, playback).map_err(|error| {
                    RenderError::new(RenderErrorCode::InvalidAnimation, error.to_string())
                })?;
                &animated
            }
            None => scene,
        };

        let mut report = RenderReport {
            width: options.width,
            height: options.height,
            ..RenderReport::default()
        };
        let mut warnings = Warnings::default();
        let instances = collect_instances(scene, options, &mut report)?;
        let decoded = prepare_images(scene, &mut warnings);
        let images = upload_images(
            &self.device,
            &self.queue,
            &decoded,
            limits.max_texture_dimension_2d,
        )?;
        let materials = prepare_materials(
            scene,
            &decoded,
            &images,
            &self.device,
            &self.material_layout,
            &self.dummy_view,
            &mut warnings,
        )?;
        let (lights, ignored_lights) =
            resolve_lights(scene, &instances, &options.lighting, &mut warnings);
        for light in &lights {
            match light {
                GpuResolvedLight::Directional { .. } => report.directional_lights += 1,
                GpuResolvedLight::Point { .. } => report.point_lights += 1,
                GpuResolvedLight::Spot { .. } => report.spot_lights += 1,
            }
        }
        report.ignored_lights = ignored_lights;
        let prepared = prepare_geometry(
            scene,
            &instances,
            &materials,
            view_projection,
            options,
            &mut report,
            &mut warnings,
        )?;
        let uniform = build_uniform(view_projection, camera.eye, &options.lighting, &lights);
        let frame = self.render_geometry(
            &prepared.vertices,
            &prepared.draws,
            &materials,
            &uniform,
            options.background,
            options.width,
            options.height,
            &mut report,
        )?;

        report.warnings = warnings.into_items();
        Ok(RenderOutput { frame, report })
    }

    fn render_geometry(
        &self,
        vertices: &[SceneVertex],
        draws: &[DrawCall],
        materials: &PreparedMaterials,
        uniform: &SceneUniform,
        background: Color,
        width: u32,
        height: u32,
        report: &mut RenderReport,
    ) -> Result<ninocut_render::Frame, RenderError> {
        let limits = self.device.limits();

        let color_texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ninocut 3d color target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let color_view = color_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ninocut 3d depth target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth_view = depth_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let uniform_buffer =
            self.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("ninocut 3d scene uniform"),
                    contents: bytemuck::bytes_of(uniform),
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ninocut 3d scene bind group"),
            layout: &self.scene_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let vertex_buffer = if vertices.is_empty() {
            None
        } else {
            let contents = bytemuck::cast_slice(vertices);
            if contents.len() as u64 > limits.max_buffer_size {
                return Err(RenderError::new(
                    RenderErrorCode::GpuRender,
                    format!(
                        "3D vertex data is {} bytes, which exceeds the device buffer limit of {}",
                        contents.len(),
                        limits.max_buffer_size
                    ),
                ));
            }
            Some(
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("ninocut 3d vertex buffer"),
                        contents,
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
            )
        };

        struct PreparedTriangle {
            draw_index: usize,
            vertex_start: u32,
        }
        let mut triangles: Vec<PreparedTriangle> = Vec::new();
        for (draw_index, draw) in draws.iter().enumerate() {
            let triangle_count = draw.vertex_count / 3;
            for triangle in 0..triangle_count {
                triangles.push(PreparedTriangle {
                    draw_index,
                    vertex_start: draw.vertex_start + triangle * 3,
                });
            }
        }
        let query_batch = (wgpu::QUERY_SET_MAX_QUERIES as usize).max(1);
        let mut query_offsets: Vec<u64> = Vec::new();
        let mut query_buffer_size = 0u64;
        for chunk in triangles.chunks(query_batch) {
            query_offsets.push(query_buffer_size);
            let bytes = (chunk.len() as u64) * (wgpu::QUERY_SIZE as u64);
            let alignment = wgpu::QUERY_RESOLVE_BUFFER_ALIGNMENT;
            let aligned = bytes.div_ceil(alignment) * alignment;
            query_buffer_size = query_buffer_size.saturating_add(aligned);
        }
        if query_buffer_size > limits.max_buffer_size {
            return Err(RenderError::new(
                RenderErrorCode::GpuRender,
                format!(
                    "3D visibility query buffer needs {query_buffer_size} bytes, which exceeds the device buffer limit of {}",
                    limits.max_buffer_size
                ),
            ));
        }
        let query_resolve_buffer = if query_buffer_size > 0 {
            Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ninocut 3d visibility query resolve buffer"),
                size: query_buffer_size,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }))
        } else {
            None
        };
        let query_readback_buffer = if query_buffer_size > 0 {
            Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ninocut 3d visibility query readback buffer"),
                size: query_buffer_size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }))
        } else {
            None
        };

        let padded_bytes_per_row = align_to(width * BYTES_PER_PIXEL, COPY_ALIGNMENT);
        let output_buffer_size = u64::from(padded_bytes_per_row) * u64::from(height);
        if output_buffer_size > limits.max_buffer_size {
            return Err(RenderError::new(
                RenderErrorCode::GpuRender,
                format!(
                    "3D readback needs {output_buffer_size} bytes, which exceeds the device buffer limit of {}",
                    limits.max_buffer_size
                ),
            ));
        }
        let output_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ninocut 3d readback buffer"),
            size: output_buffer_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ninocut 3d encoder"),
            });
        let mut query_sets = Vec::new();
        if triangles.is_empty() {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ninocut 3d pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &color_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color(background)),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
        } else {
            for (batch_index, chunk) in triangles.chunks(query_batch).enumerate() {
                let query_set = self.device.create_query_set(&wgpu::QuerySetDescriptor {
                    label: Some("ninocut 3d visibility queries"),
                    ty: wgpu::QueryType::Occlusion,
                    count: chunk.len() as u32,
                });
                let first_batch = batch_index == 0;
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some(if first_batch {
                            "ninocut 3d pass"
                        } else {
                            "ninocut 3d continuation pass"
                        }),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &color_view,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: if first_batch {
                                    wgpu::LoadOp::Clear(clear_color(background))
                                } else {
                                    wgpu::LoadOp::Load
                                },
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: Some(
                            wgpu::RenderPassDepthStencilAttachment {
                                view: &depth_view,
                                depth_ops: Some(wgpu::Operations {
                                    load: if first_batch {
                                        wgpu::LoadOp::Clear(1.0)
                                    } else {
                                        wgpu::LoadOp::Load
                                    },
                                    store: wgpu::StoreOp::Store,
                                }),
                                stencil_ops: None,
                            },
                        ),
                        timestamp_writes: None,
                        occlusion_query_set: Some(&query_set),
                    });
                    pass.set_bind_group(0, &bind_group, &[]);
                    if let Some(vertex_buffer) = &vertex_buffer {
                        pass.set_vertex_buffer(0, vertex_buffer.slice(..));
                    }
                    let mut current_draw: Option<usize> = None;
                    for (query_index, triangle) in chunk.iter().enumerate() {
                        let draw = &draws[triangle.draw_index];
                        if current_draw != Some(triangle.draw_index) {
                            pass.set_pipeline(
                                self.pipelines.select(draw.blend, draw.cull_back),
                            );
                            let material_bind_group = match draw.material {
                                MaterialSlot::Scene(index) => &materials.scene[index].bind_group,
                                MaterialSlot::Default => &materials.default.bind_group,
                            };
                            pass.set_bind_group(1, material_bind_group, &[]);
                            current_draw = Some(triangle.draw_index);
                        }
                        pass.begin_occlusion_query(query_index as u32);
                        pass.draw(triangle.vertex_start..triangle.vertex_start + 3, 0..1);
                        pass.end_occlusion_query();
                    }
                }
                if let Some(resolve_buffer) = &query_resolve_buffer {
                    encoder.resolve_query_set(
                        &query_set,
                        0..chunk.len() as u32,
                        resolve_buffer,
                        query_offsets[batch_index],
                    );
                }
                query_sets.push(query_set);
            }
        }

        encoder.copy_texture_to_buffer(
            wgpu::ImageCopyTexture {
                texture: &color_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::ImageCopyBuffer {
                buffer: &output_buffer,
                layout: wgpu::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        if let (Some(resolve_buffer), Some(readback_buffer)) =
            (&query_resolve_buffer, &query_readback_buffer)
        {
            encoder.copy_buffer_to_buffer(
                resolve_buffer,
                0,
                readback_buffer,
                0,
                query_buffer_size,
            );
        }

        self.queue.submit([encoder.finish()]);
        let _query_sets = query_sets;

        let slice = output_buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        let query_slice = query_readback_buffer.as_ref().map(|buffer| buffer.slice(..));
        let query_mapping = query_slice.as_ref().map(|query_slice| {
            let (query_sender, query_receiver) = std::sync::mpsc::channel();
            query_slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = query_sender.send(result);
            });
            query_receiver
        });
        self.device.poll(wgpu::Maintain::Wait);
        receiver
            .recv()
            .map_err(|error| {
                RenderError::new(
                    RenderErrorCode::GpuRender,
                    format!("3D readback channel failed: {error}"),
                )
            })?
            .map_err(|error| {
                RenderError::new(
                    RenderErrorCode::GpuRender,
                    format!("3D readback mapping failed: {error}"),
                )
            })?;

        let data = slice.get_mapped_range();
        let width_pixels = usize::try_from(width).map_err(|_| {
            RenderError::new(RenderErrorCode::InvalidDimensions, "frame width is out of range")
        })?;
        let height_pixels = usize::try_from(height).map_err(|_| {
            RenderError::new(
                RenderErrorCode::InvalidDimensions,
                "frame height is out of range",
            )
        })?;
        let row_stride = padded_bytes_per_row as usize;
        let mut pixels = Vec::with_capacity(width_pixels * height_pixels * 4);
        for row in 0..height_pixels {
            let start = row * row_stride;
            for column in 0..width_pixels {
                let offset = start + column * 8;
                let red = half_to_f32(u16::from_le_bytes([data[offset], data[offset + 1]]));
                let green = half_to_f32(u16::from_le_bytes([data[offset + 2], data[offset + 3]]));
                let blue = half_to_f32(u16::from_le_bytes([data[offset + 4], data[offset + 5]]));
                let alpha = half_to_f32(u16::from_le_bytes([data[offset + 6], data[offset + 7]]));
                let alpha = alpha.clamp(0.0, 1.0);
                let straight = if alpha > 0.0 {
                    Color::new(red / alpha, green / alpha, blue / alpha, alpha)
                } else {
                    Color::new(0.0, 0.0, 0.0, 0.0)
                };
                pixels.extend_from_slice(&straight.to_srgba8());
            }
        }
        drop(data);
        output_buffer.unmap();

        let mut fragments_written = 0usize;
        let mut triangles_rasterized = 0usize;
        if let (Some(query_buffer), Some(query_slice), Some(query_receiver)) = (
            query_readback_buffer.as_ref(),
            query_slice.as_ref(),
            query_mapping,
        ) {
            query_receiver
                .recv()
                .map_err(|error| {
                    RenderError::new(
                        RenderErrorCode::GpuRender,
                        format!("3D visibility query channel failed: {error}"),
                    )
                })?
                .map_err(|error| {
                    RenderError::new(
                        RenderErrorCode::GpuRender,
                        format!("3D visibility query mapping failed: {error}"),
                    )
                })?;
            let query_data = query_slice.get_mapped_range();
            for (batch_index, chunk) in triangles.chunks(query_batch).enumerate() {
                let base_offset = query_offsets[batch_index] as usize;
                for query_index in 0..chunk.len() {
                    let start = base_offset + query_index * 8;
                    let bytes = query_data.get(start..start + 8).ok_or_else(|| {
                        RenderError::new(
                            RenderErrorCode::GpuRender,
                            "3D visibility query readback is truncated",
                        )
                    })?;
                    let samples = u64::from_le_bytes([
                        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6],
                        bytes[7],
                    ]);
                    let samples = usize::try_from(samples).map_err(|_| {
                        RenderError::new(
                            RenderErrorCode::GpuRender,
                            "3D visibility query result is out of range",
                        )
                    })?;
                    fragments_written = fragments_written.saturating_add(samples);
                    if samples > 0 {
                        triangles_rasterized = triangles_rasterized.saturating_add(1);
                    }
                }
            }
            drop(query_data);
            query_buffer.unmap();
        }
        report.fragments_written =
            report.fragments_written.saturating_add(fragments_written);
        report.triangles_rasterized = report
            .triangles_rasterized
            .saturating_add(triangles_rasterized);

        ninocut_render::Frame::from_rgba8(width, height, pixels).map_err(RenderError::from)
    }
}

fn texture_layout_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

struct Pipelines {
    opaque_cull_back: wgpu::RenderPipeline,
    opaque_no_cull: wgpu::RenderPipeline,
    blend_cull_back: wgpu::RenderPipeline,
    blend_no_cull: wgpu::RenderPipeline,
}

impl Pipelines {
    fn select(&self, blend: bool, cull_back: bool) -> &wgpu::RenderPipeline {
        match (blend, cull_back) {
            (false, true) => &self.opaque_cull_back,
            (false, false) => &self.opaque_no_cull,
            (true, true) => &self.blend_cull_back,
            (true, false) => &self.blend_no_cull,
        }
    }
}

const ALPHA_BLEND_STATE: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
};

fn create_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    label: &'static str,
    blend: bool,
    cull_back: bool,
) -> wgpu::RenderPipeline {
    const ATTRIBUTES: [wgpu::VertexAttribute; 6] = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x3,
        2 => Float32x3,
        3 => Float32x3,
        4 => Float32x2,
        5 => Float32x2,
    ];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: "vs_main",
            compilation_options: Default::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<SceneVertex>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &ATTRIBUTES,
            }],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: "fs_main",
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: COLOR_FORMAT,
                blend: blend.then_some(ALPHA_BLEND_STATE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: cull_back.then_some(wgpu::Face::Back),
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: !blend,
            depth_compare: wgpu::CompareFunction::Less,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
    })
}

/// Render one scene on a freshly created GPU device.
///
/// Use [`GpuSceneRenderer`] directly to reuse the device for many frames. A
/// caller that gets [`RenderErrorCode::GpuUnavailable`],
/// [`RenderErrorCode::GpuDevice`], or [`RenderErrorCode::GpuRender`] should
/// fall back to [`crate::render_animated_scene`].
pub fn render_gpu_scene(
    scene: &Scene3D,
    camera: &ViewCamera,
    options: &RenderOptions,
    playback: Option<&AnimationPlayback>,
) -> Result<RenderOutput, RenderError> {
    GpuSceneRenderer::new()?.render(scene, camera, options, playback)
}

/// Whether a Vulkan or DX12 adapter is visible.
///
/// This probes adapter availability without creating a logical device. Device
/// creation can still fail afterwards and is reported as
/// [`RenderErrorCode::GpuDevice`].
#[must_use]
pub fn gpu_available() -> bool {
    gpu_adapter_info().is_some()
}

/// Adapter identity without creating a device, if a GPU is visible.
#[must_use]
pub fn gpu_adapter_info() -> Option<GpuAdapterInfo> {
    pollster::block_on(async {
        let requested = std::env::var("NINOCUT_GPU_ADAPTER").ok();
        for backend in [wgpu::Backends::VULKAN, wgpu::Backends::DX12] {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: backend,
                ..Default::default()
            });
            let adapter = if let Some(requested) = requested.as_deref() {
                let index = requested.parse::<usize>().ok();
                instance
                    .enumerate_adapters(backend)
                    .into_iter()
                    .enumerate()
                    .find(|(position, adapter)| {
                        let info = adapter.get_info();
                        index == Some(*position)
                            || (!requested.is_empty()
                                && info.name.to_ascii_lowercase().contains(
                                    &requested.to_ascii_lowercase(),
                                ))
                    })
                    .map(|(_, adapter)| adapter)
            } else {
                request_adapter_with_fallback(&instance).await
            };
            if let Some(adapter) = adapter {
                return Some(GpuAdapterInfo::from(adapter.get_info()));
            }
        }
        None
    })
}

// ---------------------------------------------------------------------------
// GPU data layouts
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct SceneVertex {
    position: [f32; 3],
    normal: [f32; 3],
    tangent: [f32; 3],
    bitangent: [f32; 3],
    uv: [f32; 2],
    uv_normal: [f32; 2],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
struct GpuLightUniform {
    position: [f32; 4],
    direction: [f32; 4],
    color: [f32; 4],
    params: [f32; 4],
}

const LIGHT_ZERO: GpuLightUniform = GpuLightUniform {
    position: [0.0; 4],
    direction: [0.0; 4],
    color: [0.0; 4],
    params: [0.0; 4],
};

#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct SceneUniform {
    view_projection: [[f32; 4]; 4],
    eye_position: [f32; 4],
    ambient: [f32; 4],
    light_count: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
    lights: [GpuLightUniform; MAX_GPU_LIGHTS],
}

#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct MaterialUniform {
    base_color: [f32; 4],
    emissive_metallic: [f32; 4],
    roughness_alpha: [f32; 4],
    flags: [u32; 4],
    base_params: [u32; 4],
    mr_params: [u32; 4],
    normal_params: [u32; 4],
    occlusion_params: [u32; 4],
    emissive_params: [u32; 4],
}

#[derive(Debug, Clone, Copy)]
enum MaterialSlot {
    Scene(usize),
    Default,
}

#[derive(Debug, Clone, Copy)]
struct DrawCall {
    vertex_start: u32,
    vertex_count: u32,
    blend: bool,
    cull_back: bool,
    material: MaterialSlot,
}

#[derive(Debug, Clone, Copy)]
struct Instance {
    node: usize,
    world: Mat4,
}

struct PreparedScene {
    vertices: Vec<SceneVertex>,
    draws: Vec<DrawCall>,
}

// ---------------------------------------------------------------------------
// Scene traversal
// ---------------------------------------------------------------------------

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
// Images, materials, and GPU bindings
// ---------------------------------------------------------------------------

struct DecodedImages {
    srgb: Vec<Option<DecodedImage>>,
    linear: Vec<Option<DecodedImage>>,
}

impl DecodedImages {
    fn table(&self, space: TextureColorSpace) -> &[Option<DecodedImage>] {
        match space {
            TextureColorSpace::Srgb => &self.srgb,
            TextureColorSpace::Linear => &self.linear,
        }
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

fn prepare_images(scene: &Scene3D, warnings: &mut Warnings) -> DecodedImages {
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

    DecodedImages { srgb, linear }
}

struct UploadedTexture {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
}

struct GpuImages {
    srgb: Vec<Option<UploadedTexture>>,
    linear: Vec<Option<UploadedTexture>>,
}

impl GpuImages {
    fn view(&self, image: usize, space: TextureColorSpace) -> Option<&wgpu::TextureView> {
        let table = match space {
            TextureColorSpace::Srgb => &self.srgb,
            TextureColorSpace::Linear => &self.linear,
        };
        table
            .get(image)
            .and_then(Option::as_ref)
            .map(|uploaded| &uploaded.view)
    }
}

fn upload_images(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    images: &DecodedImages,
    limit: u32,
) -> Result<GpuImages, RenderError> {
    let srgb = upload_table(device, queue, &images.srgb, TextureColorSpace::Srgb, limit)?;
    let linear = upload_table(device, queue, &images.linear, TextureColorSpace::Linear, limit)?;
    Ok(GpuImages { srgb, linear })
}

fn upload_table(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    table: &[Option<DecodedImage>],
    space: TextureColorSpace,
    limit: u32,
) -> Result<Vec<Option<UploadedTexture>>, RenderError> {
    let mut uploaded = Vec::with_capacity(table.len());
    for (index, image) in table.iter().enumerate() {
        match image {
            Some(image) => uploaded.push(Some(upload_image(device, queue, image, space, index, limit)?)),
            None => uploaded.push(None),
        }
    }
    Ok(uploaded)
}

fn upload_image(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    image: &DecodedImage,
    space: TextureColorSpace,
    index: usize,
    limit: u32,
) -> Result<UploadedTexture, RenderError> {
    if image.width > limit || image.height > limit {
        return Err(RenderError::new(
            RenderErrorCode::GpuRender,
            format!(
                "texture image {index} is {}x{} and exceeds the device 2D texture limit of {limit}",
                image.width, image.height
            ),
        ));
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ninocut 3d image"),
        size: wgpu::Extent3d {
            width: image.width,
            height: image.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: SOURCE_TEXTURE_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let encoded = encode_image_bytes(image, space);
    let row_bytes = image.width * TEXTURE_BYTES_PER_PIXEL;
    let padded_row = align_to(row_bytes, COPY_ALIGNMENT);
    let row_bytes = row_bytes as usize;
    let padded_row = padded_row as usize;
    let height = image.height as usize;
    let mut padded = vec![0u8; padded_row * height];
    for row in 0..height {
        let source_start = row * row_bytes;
        let destination_start = row * padded_row;
        padded[destination_start..destination_start + row_bytes]
            .copy_from_slice(&encoded[source_start..source_start + row_bytes]);
    }
    queue.write_texture(
        wgpu::ImageCopyTexture {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &padded,
        wgpu::ImageDataLayout {
            offset: 0,
            bytes_per_row: Some(padded_row as u32),
            rows_per_image: Some(image.height),
        },
        wgpu::Extent3d {
            width: image.width,
            height: image.height,
            depth_or_array_layers: 1,
        },
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    Ok(UploadedTexture {
        _texture: texture,
        view,
    })
}

fn encode_image_bytes(image: &DecodedImage, space: TextureColorSpace) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(image.pixels.len() * 4);
    for pixel in &image.pixels {
        match space {
            TextureColorSpace::Srgb => {
                let color = Color::new(pixel[0], pixel[1], pixel[2], pixel[3]);
                bytes.extend_from_slice(&color.to_srgba8());
            }
            TextureColorSpace::Linear => {
                for value in pixel {
                    bytes.push(linear_channel_to_u8(*value));
                }
            }
        }
    }
    bytes
}

fn linear_channel_to_u8(value: f32) -> u8 {
    if value.is_finite() {
        (value.clamp(0.0, 1.0) * 255.0).round() as u8
    } else {
        0
    }
}

#[derive(Debug, Clone, Copy)]
struct GpuTextureBinding {
    image: usize,
    sampler: ImageSampler,
    tex_coord: u32,
    color_space: TextureColorSpace,
}

#[derive(Debug, Clone, Copy)]
struct MaterialInfo {
    base_color: Color,
    metallic: f32,
    roughness: f32,
    emissive: Vec3,
    alpha_mode: AlphaMode,
    alpha_cutoff: f32,
    double_sided: bool,
    base_color_texture: Option<GpuTextureBinding>,
    metallic_roughness_texture: Option<GpuTextureBinding>,
    normal_texture: Option<GpuTextureBinding>,
    normal_scale: f32,
    occlusion_texture: Option<GpuTextureBinding>,
    occlusion_strength: f32,
    emissive_texture: Option<GpuTextureBinding>,
}

impl MaterialInfo {
    fn default_material() -> Self {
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

    fn uniform(&self) -> MaterialUniform {
        let alpha_mode = match self.alpha_mode {
            AlphaMode::Opaque => 0u32,
            AlphaMode::Mask => 1u32,
            AlphaMode::Blend => 2u32,
        };
        let mut texture_flags = 0u32;
        if self.base_color_texture.is_some() {
            texture_flags |= 1;
        }
        if self.metallic_roughness_texture.is_some() {
            texture_flags |= 2;
        }
        if self.normal_texture.is_some() {
            texture_flags |= 4;
        }
        if self.occlusion_texture.is_some() {
            texture_flags |= 8;
        }
        if self.emissive_texture.is_some() {
            texture_flags |= 16;
        }
        MaterialUniform {
            base_color: self.base_color.to_array(),
            emissive_metallic: [
                self.emissive.x.max(0.0),
                self.emissive.y.max(0.0),
                self.emissive.z.max(0.0),
                self.metallic,
            ],
            roughness_alpha: [
                self.roughness,
                self.alpha_cutoff,
                self.normal_scale,
                self.occlusion_strength,
            ],
            flags: [alpha_mode, texture_flags, 0, 0],
            base_params: texture_params(self.base_color_texture),
            mr_params: texture_params(self.metallic_roughness_texture),
            normal_params: texture_params(self.normal_texture),
            occlusion_params: texture_params(self.occlusion_texture),
            emissive_params: texture_params(self.emissive_texture),
        }
    }
}

fn texture_params(binding: Option<GpuTextureBinding>) -> [u32; 4] {
    let Some(binding) = binding else {
        return [0; 4];
    };
    let wrap_s = match binding.sampler.wrap_s {
        WrappingMode::ClampToEdge => 0,
        WrappingMode::Repeat => 1,
        WrappingMode::MirroredRepeat => 2,
    };
    let wrap_t = match binding.sampler.wrap_t {
        WrappingMode::ClampToEdge => 0,
        WrappingMode::Repeat => 1,
        WrappingMode::MirroredRepeat => 2,
    };
    let mag_filter = match binding.sampler.mag_filter {
        MagFilter::Nearest => 0,
        MagFilter::Linear => 1,
    };
    [wrap_s, wrap_t, mag_filter, 1]
}

fn prepare_materials(
    scene: &Scene3D,
    decoded: &DecodedImages,
    images: &GpuImages,
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    dummy_view: &wgpu::TextureView,
    warnings: &mut Warnings,
) -> Result<PreparedMaterials, RenderError> {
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
            decoded,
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
            decoded,
            material.metallic_roughness_texture,
            TextureColorSpace::Linear,
            warnings,
        );
        let normal_texture = bind_texture(
            scene,
            decoded,
            material.normal_texture,
            TextureColorSpace::Linear,
            warnings,
        );
        let occlusion_texture = bind_texture(
            scene,
            decoded,
            material.occlusion_texture,
            TextureColorSpace::Linear,
            warnings,
        );
        let emissive_texture = bind_texture(
            scene,
            decoded,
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

        let info = MaterialInfo {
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
        };
        let (bind_group, uniform_buffer) =
            build_material_binding(device, layout, dummy_view, Some(images), info);
        prepared.push(PreparedGpuMaterial {
            info,
            bind_group,
            _uniform_buffer: uniform_buffer,
        });
    }

    let default_info = MaterialInfo::default_material();
    let (default_bind_group, default_buffer) =
        build_material_binding(device, layout, dummy_view, None, default_info);
    Ok(PreparedMaterials {
        scene: prepared,
        default: PreparedGpuMaterial {
            info: default_info,
            bind_group: default_bind_group,
            _uniform_buffer: default_buffer,
        },
    })
}

struct PreparedGpuMaterial {
    info: MaterialInfo,
    bind_group: wgpu::BindGroup,
    _uniform_buffer: wgpu::Buffer,
}

struct PreparedMaterials {
    scene: Vec<PreparedGpuMaterial>,
    default: PreparedGpuMaterial,
}

fn build_material_binding(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    dummy_view: &wgpu::TextureView,
    images: Option<&GpuImages>,
    info: MaterialInfo,
) -> (wgpu::BindGroup, wgpu::Buffer) {
    let uniform = info.uniform();
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("ninocut 3d material uniform"),
        contents: bytemuck::bytes_of(&uniform),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let base_view = material_texture_view(images, dummy_view, info.base_color_texture);
    let mr_view = material_texture_view(images, dummy_view, info.metallic_roughness_texture);
    let normal_view = material_texture_view(images, dummy_view, info.normal_texture);
    let occlusion_view = material_texture_view(images, dummy_view, info.occlusion_texture);
    let emissive_view = material_texture_view(images, dummy_view, info.emissive_texture);
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ninocut 3d material bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(base_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(mr_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(normal_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(occlusion_view),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(emissive_view),
            },
        ],
    });
    (bind_group, buffer)
}

fn material_texture_view<'a>(
    images: Option<&'a GpuImages>,
    dummy_view: &'a wgpu::TextureView,
    binding: Option<GpuTextureBinding>,
) -> &'a wgpu::TextureView {
    binding
        .and_then(|binding| {
            images.and_then(|images| images.view(binding.image, binding.color_space))
        })
        .unwrap_or(dummy_view)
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
    images: &DecodedImages,
    reference: Option<TextureRef>,
    color_space: TextureColorSpace,
    warnings: &mut Warnings,
) -> Option<GpuTextureBinding> {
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
        .map_or_else(
            || ImageSampler {
                wrap_s: WrappingMode::Repeat,
                wrap_t: WrappingMode::Repeat,
                mag_filter: MagFilter::Linear,
            },
            |sampler| ImageSampler {
                wrap_s: sampler.wrap_s,
                wrap_t: sampler.wrap_t,
                mag_filter: sampler.mag_filter.unwrap_or(MagFilter::Linear),
            },
        );
    Some(GpuTextureBinding {
        image: source,
        sampler,
        tex_coord: reference.tex_coord,
        color_space,
    })
}

// ---------------------------------------------------------------------------
// Lights
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
enum GpuResolvedLight {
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

fn resolve_lights(
    scene: &Scene3D,
    instances: &[Instance],
    lighting: &Lighting,
    warnings: &mut Warnings,
) -> (Vec<GpuResolvedLight>, usize) {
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
                        Some(GpuResolvedLight::Directional {
                            direction,
                            color,
                            intensity,
                        })
                    }
                }
                LightKind::Point => Some(GpuResolvedLight::Point {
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
                        Some(GpuResolvedLight::Spot {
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
                if lights.len() >= MAX_GPU_LIGHTS {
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
                lights.push(GpuResolvedLight::Directional {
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

fn build_uniform(
    view_projection: Mat4,
    eye: Vec3,
    lighting: &Lighting,
    lights: &[GpuResolvedLight],
) -> SceneUniform {
    let mut uniform = SceneUniform {
        view_projection: view_projection.to_cols_array_2d(),
        eye_position: [eye.x, eye.y, eye.z, 1.0],
        ambient: [
            lighting.ambient.r.max(0.0),
            lighting.ambient.g.max(0.0),
            lighting.ambient.b.max(0.0),
            1.0,
        ],
        light_count: lights.len().min(MAX_GPU_LIGHTS) as u32,
        _pad0: 0,
        _pad1: 0,
        _pad2: 0,
        lights: [LIGHT_ZERO; MAX_GPU_LIGHTS],
    };
    for (slot, light) in uniform
        .lights
        .iter_mut()
        .zip(lights.iter().take(MAX_GPU_LIGHTS))
    {
        *slot = match *light {
            GpuResolvedLight::Directional {
                direction,
                color,
                intensity,
            } => GpuLightUniform {
                position: [0.0, 0.0, 0.0, 0.0],
                direction: [-direction.x, -direction.y, -direction.z, 0.0],
                color: [color.x, color.y, color.z, 1.0],
                params: [intensity, -1.0, 0.0, 0.0],
            },
            GpuResolvedLight::Point {
                position,
                range,
                color,
                intensity,
            } => GpuLightUniform {
                position: [position.x, position.y, position.z, 1.0],
                direction: [0.0; 4],
                color: [color.x, color.y, color.z, 1.0],
                params: [intensity, range.unwrap_or(-1.0), 0.0, 0.0],
            },
            GpuResolvedLight::Spot {
                position,
                direction,
                range,
                inner_cos,
                outer_cos,
                color,
                intensity,
            } => GpuLightUniform {
                position: [position.x, position.y, position.z, 2.0],
                direction: [-direction.x, -direction.y, -direction.z, 0.0],
                color: [color.x, color.y, color.z, 1.0],
                params: [
                    intensity,
                    range.unwrap_or(-1.0),
                    inner_cos,
                    outer_cos,
                ],
            },
        };
    }
    uniform
}

// ---------------------------------------------------------------------------
// Geometry preparation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClipClass {
    Whole,
    Clipped,
    Culled,
    NonFinite,
}

fn clip_plane_distance(vertex: [f32; 4], far: bool) -> f32 {
    if far {
        vertex[3] - vertex[2]
    } else {
        vertex[2]
    }
}

fn clip_polygon_plane(input: &[[f32; 4]], far: bool, output: &mut [[f32; 4]; 8]) -> usize {
    if input.is_empty() {
        return 0;
    }
    let mut count = 0;
    for index in 0..input.len() {
        let current = input[index];
        let next = input[(index + 1) % input.len()];
        let current_distance = clip_plane_distance(current, far);
        let next_distance = clip_plane_distance(next, far);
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
                let mut interpolated = [0.0f32; 4];
                for (component, value) in interpolated.iter_mut().enumerate() {
                    *value = current[component] + (next[component] - current[component]) * factor;
                }
                output[count] = interpolated;
                count += 1;
            }
        }
    }
    count
}

fn classify_triangle_clip(
    view_projection: Mat4,
    a: Vec3,
    b: Vec3,
    c: Vec3,
) -> ClipClass {
    let mut polygon = [[0.0f32; 4]; 3];
    for (slot, point) in polygon.iter_mut().zip([a, b, c]) {
        let clip = view_projection.transform_homogeneous([point.x, point.y, point.z, 1.0]);
        if !clip.iter().all(|value| value.is_finite()) {
            return ClipClass::NonFinite;
        }
        *slot = clip;
    }
    let needs_near = polygon.iter().any(|vertex| vertex[2] < 0.0);
    let needs_far = polygon
        .iter()
        .any(|vertex| vertex[3] - vertex[2] < 0.0);
    if !needs_near && !needs_far {
        return ClipClass::Whole;
    }
    let mut near_buffer = [[0.0f32; 4]; 8];
    let mut far_buffer = [[0.0f32; 4]; 8];
    let mut clipped: &[[f32; 4]] = &polygon[..];
    let mut count = 3;
    if needs_near {
        count = clip_polygon_plane(clipped, false, &mut near_buffer);
        clipped = &near_buffer[..count];
    }
    if needs_far {
        let input = clipped;
        count = clip_polygon_plane(input, true, &mut far_buffer);
    }
    if count < 3 {
        ClipClass::Culled
    } else {
        ClipClass::Clipped
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct PreparedVertex {
    world: Vec3,
    normal: Vec3,
    uv: Vec2,
    uv_normal: Vec2,
}

#[derive(Debug, Clone, Copy, Default)]
struct TangentFrame {
    tangent: Vec3,
    bitangent: Vec3,
}

impl TangentFrame {
    const ZERO: Self = Self {
        tangent: Vec3::ZERO,
        bitangent: Vec3::ZERO,
    };
}

fn prepare_geometry(
    scene: &Scene3D,
    instances: &[Instance],
    materials: &PreparedMaterials,
    view_projection: Mat4,
    options: &RenderOptions,
    report: &mut RenderReport,
    warnings: &mut Warnings,
) -> Result<PreparedScene, RenderError> {
    let mut vertices = Vec::new();
    let mut draws = Vec::new();

    for instance in instances {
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
            let material_slot = match primitive.material {
                Some(index) => {
                    if index >= materials.scene.len() {
                        return Err(RenderError::new(
                            RenderErrorCode::InvalidMaterial,
                            format!("primitive references missing material {index}"),
                        ));
                    }
                    MaterialSlot::Scene(index)
                }
                None => MaterialSlot::Default,
            };
            let info = match material_slot {
                MaterialSlot::Scene(index) => &materials.scene[index].info,
                MaterialSlot::Default => &materials.default.info,
            };
            let triangles = triangle_indices(primitive, warnings);
            if triangles.is_empty() {
                continue;
            }

            let uv_set = info.base_color_texture.map_or(0, |binding| binding.tex_coord);
            let normal_uv_set = info.normal_texture.map_or(0, |binding| binding.tex_coord);
            let tex_coords = primitive.tex_coords.get(uv_set as usize);
            if info.base_color_texture.is_some() && tex_coords.is_none() {
                warnings.push(
                    "missing_uv_set",
                    format!(
                        "material requests TEXCOORD_{uv_set} but the primitive has no such set"
                    ),
                );
            }
            let normal_tex_coords = primitive.tex_coords.get(normal_uv_set as usize);
            if info.normal_texture.is_some() && normal_tex_coords.is_none() {
                warnings.push(
                    "missing_normal_uv_set",
                    format!(
                        "normal map requests TEXCOORD_{normal_uv_set} but the primitive has no such set"
                    ),
                );
            }
            let prepared_vertices = prepare_vertices(
                primitive,
                instance.world,
                joint_matrices.as_deref(),
                tex_coords.map(|set| set.as_slice()),
                normal_tex_coords.map(|set| set.as_slice()),
                warnings,
            )?;

            let vertex_start = u32::try_from(vertices.len()).map_err(|_| {
                RenderError::new(
                    RenderErrorCode::GpuRender,
                    "3D vertex count exceeds the u32 draw limit",
                )
            })?;
            let mut emitted = 0u32;
            for triangle in triangles {
                report.triangles_submitted += 1;
                let mut corners = [PreparedVertex::default(); 3];
                let mut valid = true;
                for (corner, index) in corners.iter_mut().zip(triangle) {
                    let Some(vertex) = prepared_vertices.get(index as usize) else {
                        valid = false;
                        break;
                    };
                    *corner = *vertex;
                }
                if !valid {
                    warnings.push(
                        "invalid_index",
                        format!(
                            "primitive index points outside its {} vertices",
                            primitive.positions.len()
                        ),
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
                if corners
                    .iter()
                    .all(|corner| corner.normal.length() <= 1.0e-8)
                {
                    warnings.push(
                        "degenerate_triangle",
                        "triangle has no usable geometric normal".to_string(),
                    );
                    report.triangles_degenerate += 1;
                    continue;
                }
                match classify_triangle_clip(
                    view_projection,
                    corners[0].world,
                    corners[1].world,
                    corners[2].world,
                ) {
                    ClipClass::Clipped => report.triangles_clipped += 1,
                    ClipClass::Whole | ClipClass::Culled | ClipClass::NonFinite => {}
                }
                for corner in corners {
                    vertices.push(SceneVertex {
                        position: corner.world.to_array(),
                        normal: corner.normal.to_array(),
                        tangent: tangent_frame.tangent.to_array(),
                        bitangent: tangent_frame.bitangent.to_array(),
                        uv: corner.uv.to_array(),
                        uv_normal: corner.uv_normal.to_array(),
                    });
                }
                emitted = emitted.checked_add(3).ok_or_else(|| {
                    RenderError::new(
                        RenderErrorCode::GpuRender,
                        "3D vertex count exceeds the u32 draw limit",
                    )
                })?;
            }
            if emitted > 0 {
                draws.push(DrawCall {
                    vertex_start,
                    vertex_count: emitted,
                    blend: info.alpha_mode == AlphaMode::Blend,
                    cull_back: options.cull == CullMode::Back && !info.double_sided,
                    material: material_slot,
                });
            }
        }
    }

    Ok(PreparedScene { vertices, draws })
}

fn prepare_vertices(
    primitive: &Primitive,
    world: Mat4,
    joint_matrices: Option<&[Mat4]>,
    tex_coords: Option<&[Vec2]>,
    normal_tex_coords: Option<&[Vec2]>,
    warnings: &mut Warnings,
) -> Result<Vec<PreparedVertex>, RenderError> {
    let node_normal = world.normal_matrix();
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
                            None => (
                                world.transform_point(position),
                                transform_normal(node_normal, source_normal),
                            ),
                        }
                    }
                    _ => {
                        warnings.push(
                            "missing_skin_attributes",
                            "skinned primitive lacks JOINTS_0 or WEIGHTS_0 for some vertices"
                                .to_string(),
                        );
                        (
                            world.transform_point(position),
                            transform_normal(node_normal, source_normal),
                        )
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

fn corner_normal(corners: &[PreparedVertex; 3]) -> Vec3 {
    let edge_a = corners[1].world.sub(corners[0].world);
    let edge_b = corners[2].world.sub(corners[0].world);
    edge_a.cross(edge_b).normalize_or(Vec3::ZERO)
}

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
                format!(
                    "primitive mode {:?} is skipped by the GPU renderer",
                    primitive.mode
                ),
            );
            return triangles;
        }
    }
    triangles
}

// ---------------------------------------------------------------------------
// Readback helpers
// ---------------------------------------------------------------------------

fn half_to_f32(bits: u16) -> f32 {
    let sign = if (bits & 0x8000) != 0 { -1.0f32 } else { 1.0f32 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let mantissa = f32::from(bits & 0x03ff) / 1024.0;
    match exponent {
        0 => sign * mantissa * 2.0f32.powi(-14),
        31 => {
            if mantissa == 0.0 {
                sign * f32::INFINITY
            } else {
                f32::NAN
            }
        }
        _ => sign * (1.0 + mantissa) * 2.0f32.powi(exponent - 15),
    }
}

fn clear_color(background: Color) -> wgpu::Color {
    let alpha = if background.a.is_finite() {
        background.a.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let channel = |value: f32| {
        if value.is_finite() {
            f64::from((value * alpha).clamp(0.0, 1.0))
        } else {
            0.0
        }
    };
    wgpu::Color {
        r: channel(background.r),
        g: channel(background.g),
        b: channel(background.b),
        a: f64::from(alpha),
    }
}

fn align_to(value: u32, alignment: u32) -> u32 {
    value.div_ceil(alignment) * alignment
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

#[cfg(test)]
mod tests {
    use super::{
        GpuLightUniform, LIGHT_ZERO, MaterialInfo, MaterialUniform, SceneUniform, SceneVertex,
        align_to, encode_image_bytes, half_to_f32, texture_params,
    };
    use crate::model::{MagFilter, WrappingMode};
    use crate::texture::{DecodedImage, ImageSampler, TextureColorSpace};
    use crate::math::Mat4;
    use ninocut_core::{Color, Vec3};

    #[test]
    fn vertex_layout_matches_the_wgsl_attributes() {
        assert_eq!(std::mem::size_of::<SceneVertex>(), 64);
        assert_eq!(std::mem::size_of::<GpuLightUniform>(), 64);
        assert_eq!(std::mem::size_of::<SceneUniform>(), 624);
        assert_eq!(std::mem::size_of::<MaterialUniform>(), 144);
        assert_eq!(align_to(4, 256), 256);
        assert_eq!(align_to(512, 256), 512);
    }

    #[test]
    fn half_float_conversion_matches_known_values() {
        assert_eq!(half_to_f32(0x0000), 0.0);
        assert_eq!(half_to_f32(0x3c00), 1.0);
        assert_eq!(half_to_f32(0x3800), 0.5);
        assert_eq!(half_to_f32(0xbc00), -1.0);
        assert!((half_to_f32(0x3555) - 0.333_251_95).abs() < 1.0e-6);
        assert!((half_to_f32(0x0001) - 5.960_464_5e-8).abs() < 1.0e-12);
        assert!(half_to_f32(0x7c00).is_infinite());
        assert!(half_to_f32(0x7e00).is_nan());
    }

    #[test]
    fn image_encoding_round_trips_decoded_values() {
        let srgb = DecodedImage::new(
            2,
            1,
            vec![
                Color::from_srgba8(255, 0, 0, 255).to_array(),
                Color::from_srgba8(10, 128, 250, 64).to_array(),
            ],
        )
        .expect("image");
        assert_eq!(
            encode_image_bytes(&srgb, TextureColorSpace::Srgb),
            vec![255, 0, 0, 255, 10, 128, 250, 64]
        );
        let linear = DecodedImage::new(
            1,
            1,
            vec![[128.0 / 255.0, 64.0 / 255.0, 1.0, 0.0]],
        )
        .expect("image");
        assert_eq!(
            encode_image_bytes(&linear, TextureColorSpace::Linear),
            vec![128, 64, 255, 0]
        );
    }

    #[test]
    fn material_uniform_encodes_flags_and_sampler_modes() {
        let mut info = MaterialInfo::default_material();
        assert_eq!(info.uniform().flags, [0, 0, 0, 0]);
        assert_eq!(info.uniform().base_params, [0, 0, 0, 0]);

        let binding = super::GpuTextureBinding {
            image: 0,
            sampler: ImageSampler {
                wrap_s: WrappingMode::ClampToEdge,
                wrap_t: WrappingMode::MirroredRepeat,
                mag_filter: MagFilter::Nearest,
            },
            tex_coord: 1,
            color_space: TextureColorSpace::Linear,
        };
        info.base_color_texture = Some(binding);
        info.alpha_mode = crate::model::AlphaMode::Mask;
        info.alpha_cutoff = 0.25;
        let uniform = info.uniform();
        assert_eq!(uniform.flags[0], 1);
        assert_eq!(uniform.flags[1], 1);
        assert_eq!(uniform.base_params, [0, 2, 0, 1]);
        assert_eq!(uniform.roughness_alpha[1], 0.25);
        assert_eq!(texture_params(None), [0, 0, 0, 0]);

        let repeat = super::GpuTextureBinding {
            sampler: ImageSampler {
                wrap_s: WrappingMode::Repeat,
                wrap_t: WrappingMode::ClampToEdge,
                mag_filter: MagFilter::Linear,
            },
            ..binding
        };
        assert_eq!(texture_params(Some(repeat)), [1, 0, 1, 1]);
    }

    #[test]
    fn scene_uniform_stores_all_three_light_kinds() {
        let lighting = crate::render::Lighting {
            ambient: Color::new(0.1, 0.2, 0.3, 1.0),
            use_scene_lights: true,
            key_light: None,
            intensity_scale: 1.0,
        };
        let lights = [
            super::GpuResolvedLight::Directional {
                direction: Vec3::new(0.0, 0.0, -1.0),
                color: Vec3::new(1.0, 0.8, 0.6),
                intensity: 2.0,
            },
            super::GpuResolvedLight::Point {
                position: Vec3::new(1.0, 2.0, 3.0),
                range: Some(7.0),
                color: Vec3::ONE,
                intensity: 4.0,
            },
            super::GpuResolvedLight::Spot {
                position: Vec3::new(-1.0, 0.0, 2.0),
                direction: Vec3::new(0.0, 0.0, -1.0),
                range: None,
                inner_cos: 0.9,
                outer_cos: 0.8,
                color: Vec3::new(0.5, 0.5, 0.5),
                intensity: 3.0,
            },
        ];
        let uniform = super::build_uniform(
            Mat4::identity(),
            Vec3::new(0.0, 0.0, 5.0),
            &lighting,
            &lights,
        );
        assert_eq!(uniform.light_count, 3);
        assert_eq!(uniform.ambient, [0.1, 0.2, 0.3, 1.0]);
        assert_eq!(uniform.lights[0].position[3], 0.0);
        assert_eq!(uniform.lights[0].direction[2], 1.0);
        assert_eq!(uniform.lights[0].params[0], 2.0);
        assert_eq!(uniform.lights[1].position, [1.0, 2.0, 3.0, 1.0]);
        assert_eq!(uniform.lights[1].params[1], 7.0);
        assert_eq!(uniform.lights[2].position[3], 2.0);
        assert_eq!(uniform.lights[2].direction[2], 1.0);
        assert_eq!(uniform.lights[2].params[2], 0.9);
        assert_eq!(uniform.lights[2].params[3], 0.8);
        assert_eq!(uniform.lights[3], LIGHT_ZERO);
    }
}