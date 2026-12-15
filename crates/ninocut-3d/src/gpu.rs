//! Optional hardware-accelerated forward renderer for imported glTF scenes.
//!
//! [`GpuSceneRenderer`] creates a headless wgpu instance, adapter, device, and
//! queue (Vulkan is tried first, then DX12) and renders to an offscreen RGBA8
//! sRGB texture with a depth buffer. The result is read back into a
//! [`ninocut_render::Frame`] with the same straight-alpha sRGB convention as the
//! CPU rasterizer, so callers can composite either backend identically.
//!
//! The renderer needs no window, surface, compositor, or network access. It
//! never reads the wall clock and uses no random values. Draw order follows the
//! deterministic glTF scene traversal order. Node hierarchy transforms and
//! linear-blend skinning are evaluated on the CPU in that order and baked into
//! world-space vertex data; the GPU rasterizes and shades those triangles.
//!
//! # Supported on the GPU path
//!
//! - The selected glTF scene, node hierarchy, matrix/TRS transforms, and
//!   [`RenderOptions::hidden_nodes`] subtrees.
//! - Indexed and non-indexed triangles, triangle strips, and triangle fans,
//!   converted to triangle lists on the CPU side.
//! - Linear-blend skinning through the same joint-matrix evaluation as the CPU
//!   renderer.
//! - Perspective and orthographic [`ViewCamera`] values.
//! - Base-color, metallic, roughness, and emissive material factors, alpha
//!   modes (opaque, mask, blend), double-sided materials, and back-face
//!   culling.
//! - Ambient plus up to [`MAX_SCENE_LIGHTS`] directional lights from the scene
//!   or the fallback key light.
//!
//! # Not supported on the GPU path
//!
//! These features are skipped and reported in [`RenderReport::warnings`]; the
//! frame is still produced with the factors that are available.
//!
//! - Base-color, metallic-roughness, normal, occlusion, and emissive textures,
//!   including texture-driven alpha and tangent-space normal mapping.
//! - Point and spot lights.
//! - Morph target geometry (the importer does not retain it for either
//!   renderer; morph weights remain animation data only).
//! - GPU visibility queries, so [`RenderReport::fragments_written`] and
//!   [`RenderReport::triangles_rasterized`] stay zero. Submitted primitives,
//!   instances, and triangles are counted.
//!
//! # Animation and camera selection
//!
//! The camera is an explicit [`ViewCamera`]; use [`ViewCamera::from_scene`] to
//! build one from a glTF camera node. Animation is explicit as well: pass
//! `AnimationPlayback::new(0, time)` to sample the first imported animation,
//! matching the CPU [`crate::render_animated_scene`] contract.
//!
//! # Determinism scope
//!
//! Identical inputs produce identical bytes on the same device and driver.
//! Hardware rasterization is deterministic for a fixed pipeline state on one
//! adapter, but exact pixels are not guaranteed to match another vendor or
//! driver. The CPU rasterizer remains the cross-machine reference and the
//! fallback when [`GpuSceneRenderer::new`] returns a typed
//! [`RenderErrorCode::GpuUnavailable`] or [`RenderErrorCode::GpuDevice`] error.
//! Blended output is quantized to 8-bit before the straight-alpha readback
//! conversion, so semi-transparent pixels can differ from the CPU reference by
//! a few code values.

use std::borrow::Cow;

use bytemuck::{Pod, Zeroable};
use ninocut_core::{Color, Vec3};
use serde::Serialize;
use wgpu::util::DeviceExt;

use crate::animation::{AnimationPlayback, apply_playback};
use crate::camera::ViewCamera;
use crate::math::{Mat4, Vec3Ext};
use crate::model::{AlphaMode, LightKind, Material, Primitive, PrimitiveMode, Scene3D};
use crate::render::skin;
use crate::render::{
    CullMode, Lighting, MAX_FRAME_PIXELS, MAX_SCENE_LIGHTS, RenderDiagnostic, RenderError,
    RenderErrorCode, RenderOptions, RenderOutput, RenderReport,
};

const MAX_GPU_LIGHTS: usize = MAX_SCENE_LIGHTS;
const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const BYTES_PER_PIXEL: u32 = 4;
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

/// A GPU 3D renderer that owns one device and queue for repeated frames.
///
/// Construction prefers Vulkan and falls back to DX12. Rendering creates
/// per-frame textures and buffers; the pipelines and device are reused.
pub struct GpuSceneRenderer {
    _instance: wgpu::Instance,
    device: wgpu::Device,
    queue: wgpu::Queue,
    bind_group_layout: wgpu::BindGroupLayout,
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
                instance
                    .request_adapter(&wgpu::RequestAdapterOptions {
                        power_preference: wgpu::PowerPreference::HighPerformance,
                        compatible_surface: None,
                        force_fallback_adapter: false,
                    })
                    .await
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
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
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
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ninocut 3d pipeline layout"),
            bind_group_layouts: &[&bind_group_layout],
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

        Ok(Self {
            _instance: instance,
            device,
            queue,
            bind_group_layout,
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
    /// sample the first imported animation. The report contains GPU-specific
    /// warnings for every skipped feature.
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
        let prepared = prepare_scene(scene, options, &mut report, &mut warnings)?;
        let lights = resolve_lights(
            scene,
            &prepared.instances,
            &options.lighting,
            &mut report,
            &mut warnings,
        );
        let uniform = build_uniform(view_projection, camera.eye, &options.lighting, &lights);
        let frame = self.render_geometry(
            &prepared.vertices,
            &prepared.draws,
            &uniform,
            options.background,
            options.width,
            options.height,
        )?;

        report.warnings = warnings.into_items();
        Ok(RenderOutput { frame, report })
    }

    fn render_geometry(
        &self,
        vertices: &[SceneVertex],
        draws: &[DrawCall],
        uniform: &SceneUniform,
        background: Color,
        width: u32,
        height: u32,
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
            layout: &self.bind_group_layout,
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
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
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
            pass.set_bind_group(0, &bind_group, &[]);
            if let Some(vertex_buffer) = &vertex_buffer {
                pass.set_vertex_buffer(0, vertex_buffer.slice(..));
                for draw in draws {
                    pass.set_pipeline(self.pipelines.select(draw.blend, draw.cull_back));
                    let end = draw.vertex_start + draw.vertex_count;
                    pass.draw(draw.vertex_start..end, 0..1);
                }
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

        self.queue.submit([encoder.finish()]);

        let slice = output_buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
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
        let row_bytes = width_pixels * 4;
        let mut pixels = Vec::with_capacity(row_bytes * height_pixels);
        for row in 0..height_pixels {
            let start = row * padded_bytes_per_row as usize;
            let end = start + row_bytes;
            pixels.extend_from_slice(&data[start..end]);
        }
        drop(data);
        output_buffer.unmap();

        unpremultiply_pixels(&mut pixels);
        ninocut_render::Frame::from_rgba8(width, height, pixels).map_err(RenderError::from)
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

fn create_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    label: &'static str,
    blend: bool,
    cull_back: bool,
) -> wgpu::RenderPipeline {
    const ATTRIBUTES: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x3,
        2 => Float32x4,
        3 => Float32x3,
        4 => Float32,
        5 => Float32,
        6 => Float32,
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
                blend: blend.then_some(wgpu::BlendState::ALPHA_BLENDING),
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
/// caller that gets [`RenderErrorCode::GpuUnavailable`] or
/// [`RenderErrorCode::GpuDevice`] should fall back to
/// [`crate::render_animated_scene`].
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
                instance
                    .request_adapter(&wgpu::RequestAdapterOptions {
                        power_preference: wgpu::PowerPreference::HighPerformance,
                        compatible_surface: None,
                        force_fallback_adapter: false,
                    })
                    .await
            };
            if let Some(adapter) = adapter {
                return Some(GpuAdapterInfo::from(adapter.get_info()));
            }
        }
        None
    })
}

// ---------------------------------------------------------------------------
// Scene preparation
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct SceneVertex {
    position: [f32; 3],
    normal: [f32; 3],
    color: [f32; 4],
    emissive: [f32; 3],
    alpha_cutoff: f32,
    metallic: f32,
    roughness: f32,
}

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
    light_directions: [[f32; 4]; MAX_GPU_LIGHTS],
    light_colors: [[f32; 4]; MAX_GPU_LIGHTS],
}

#[derive(Debug, Clone, Copy)]
struct DrawCall {
    vertex_start: u32,
    vertex_count: u32,
    blend: bool,
    cull_back: bool,
}

#[derive(Debug, Clone, Copy)]
struct Instance {
    node: usize,
    world: Mat4,
}

struct PreparedScene {
    vertices: Vec<SceneVertex>,
    draws: Vec<DrawCall>,
    instances: Vec<Instance>,
}

#[derive(Debug, Clone, Copy, Default)]
struct WorldPoint {
    position: Vec3,
    normal: Vec3,
}

#[derive(Debug, Clone, Copy)]
struct MaterialData {
    color: [f32; 4],
    emissive: [f32; 3],
    alpha_cutoff: f32,
    metallic: f32,
    roughness: f32,
    blend: bool,
    double_sided: bool,
}

#[derive(Debug, Clone, Copy)]
struct GpuLight {
    direction: Vec3,
    color: Vec3,
    intensity: f32,
}

fn prepare_scene(
    scene: &Scene3D,
    options: &RenderOptions,
    report: &mut RenderReport,
    warnings: &mut Warnings,
) -> Result<PreparedScene, RenderError> {
    let instances = collect_instances(scene, options, report)?;
    let mut vertices = Vec::new();
    let mut draws = Vec::new();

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
            let material = resolve_material(scene, primitive.material, warnings)?;
            if primitive.morph_target_count > 0 {
                warnings.push(
                    "gpu_morph_targets_ignored",
                    format!(
                        "primitive on node {} has {} morph targets; morph geometry is not imported and the GPU renderer draws the base mesh",
                        instance.node, primitive.morph_target_count
                    ),
                );
            }
            for position in &primitive.positions {
                if !position.is_finite() {
                    return Err(RenderError::new(
                        RenderErrorCode::InvalidScene,
                        format!(
                            "node {} primitive has a non-finite vertex position",
                            instance.node
                        ),
                    ));
                }
            }

            let triangles = triangle_indices(primitive, warnings);
            if triangles.is_empty() {
                continue;
            }
            let vertex_start = u32::try_from(vertices.len()).map_err(|_| {
                RenderError::new(
                    RenderErrorCode::GpuRender,
                    "3D vertex count exceeds the u32 draw limit",
                )
            })?;
            let mut emitted = 0u32;
            for triangle in triangles {
                report.triangles_submitted += 1;
                if emit_triangle(
                    primitive,
                    triangle,
                    instance.world,
                    joint_matrices.as_deref(),
                    material,
                    &mut vertices,
                    report,
                    warnings,
                )? {
                    emitted = emitted.checked_add(3).ok_or_else(|| {
                        RenderError::new(
                            RenderErrorCode::GpuRender,
                            "3D vertex count exceeds the u32 draw limit",
                        )
                    })?;
                }
            }
            if emitted > 0 {
                draws.push(DrawCall {
                    vertex_start,
                    vertex_count: emitted,
                    blend: material.blend,
                    cull_back: options.cull == CullMode::Back && !material.double_sided,
                });
            }
        }
    }

    Ok(PreparedScene {
        vertices,
        draws,
        instances,
    })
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

#[allow(clippy::too_many_arguments)]
fn emit_triangle(
    primitive: &Primitive,
    triangle: [u32; 3],
    world: Mat4,
    joint_matrices: Option<&[Mat4]>,
    material: MaterialData,
    vertices: &mut Vec<SceneVertex>,
    report: &mut RenderReport,
    warnings: &mut Warnings,
) -> Result<bool, RenderError> {
    let mut points = [WorldPoint::default(); 3];
    for (slot, index) in points.iter_mut().zip(triangle) {
        let Some(position) = primitive.positions.get(index as usize).copied() else {
            warnings.push(
                "invalid_index",
                format!(
                    "primitive index {index} points outside its {} vertices",
                    primitive.positions.len()
                ),
            );
            report.triangles_degenerate += 1;
            return Ok(false);
        };
        let source_normal = primitive
            .normals
            .get(index as usize)
            .copied()
            .unwrap_or(Vec3::ZERO);
        let (position, normal) = world_vertex(
            primitive,
            index,
            position,
            source_normal,
            world,
            joint_matrices,
            warnings,
        )?;
        *slot = WorldPoint { position, normal };
    }

    let edge_a = points[1].position.sub(points[0].position);
    let edge_b = points[2].position.sub(points[0].position);
    let face_normal = edge_a.cross(edge_b).normalize_or(Vec3::ZERO);
    if !face_normal.is_finite() || face_normal.length() <= 1.0e-8 {
        warnings.push(
            "degenerate_triangle",
            "triangle has no usable geometric normal".to_string(),
        );
        report.triangles_degenerate += 1;
        return Ok(false);
    }

    for point in &mut points {
        if !point.normal.is_finite() || point.normal.length() <= 1.0e-8 {
            point.normal = face_normal;
        }
        point.normal = point.normal.normalize_or(Vec3::ZERO);
    }

    for point in points {
        vertices.push(SceneVertex {
            position: point.position.to_array(),
            normal: point.normal.to_array(),
            color: material.color,
            emissive: material.emissive,
            alpha_cutoff: material.alpha_cutoff,
            metallic: material.metallic,
            roughness: material.roughness,
        });
    }
    Ok(true)
}

fn world_vertex(
    primitive: &Primitive,
    index: u32,
    position: Vec3,
    source_normal: Vec3,
    world: Mat4,
    joint_matrices: Option<&[Mat4]>,
    warnings: &mut Warnings,
) -> Result<(Vec3, Vec3), RenderError> {
    let (position, matrix) = match joint_matrices {
        Some(matrices) => {
            let joints = primitive
                .joints_0
                .as_ref()
                .and_then(|set| set.get(index as usize));
            let weights = primitive
                .weights_0
                .as_ref()
                .and_then(|set| set.get(index as usize));
            match (joints, weights) {
                (Some(joints), Some(weights)) => {
                    match skin::blend_joint_matrix(*joints, *weights, matrices)? {
                        Some(matrix) => (matrix.transform_point(position), Some(matrix)),
                        None => (world.transform_point(position), Some(world)),
                    }
                }
                _ => {
                    warnings.push(
                        "missing_skin_attributes",
                        "skinned primitive lacks JOINTS_0 or WEIGHTS_0 for some vertices"
                            .to_string(),
                    );
                    (world.transform_point(position), Some(world))
                }
            }
        }
        None => (world.transform_point(position), Some(world)),
    };

    let normal = matrix
        .and_then(|matrix| matrix.normal_matrix())
        .map(|normal_matrix| normal_matrix.transform_vector(source_normal))
        .unwrap_or(Vec3::ZERO);
    Ok((position, normal))
}

fn resolve_material(
    scene: &Scene3D,
    index: Option<usize>,
    warnings: &mut Warnings,
) -> Result<MaterialData, RenderError> {
    let default_material = Material::default();
    let material = match index {
        Some(index) => scene.materials.get(index).ok_or_else(|| {
            RenderError::new(
                RenderErrorCode::InvalidMaterial,
                format!("primitive references missing material {index}"),
            )
        })?,
        None => &default_material,
    };

    let factor = material.base_color_factor;
    if !factor.iter().all(|value| value.is_finite()) {
        return Err(RenderError::new(
            RenderErrorCode::InvalidMaterial,
            format!(
                "material {} has a non-finite base color factor",
                index.unwrap_or(0)
            ),
        ));
    }
    let mut color = [
        factor[0].clamp(0.0, 1.0),
        factor[1].clamp(0.0, 1.0),
        factor[2].clamp(0.0, 1.0),
        factor[3].clamp(0.0, 1.0),
    ];
    let (blend, alpha_cutoff) = match material.alpha_mode {
        AlphaMode::Opaque => {
            color[3] = 1.0;
            (false, 0.0)
        }
        AlphaMode::Mask => {
            let cutoff = material
                .alpha_cutoff
                .filter(|value| value.is_finite())
                .unwrap_or(0.5)
                .clamp(0.0, 1.0);
            (false, cutoff)
        }
        AlphaMode::Blend => (true, -1.0),
    };

    let emissive = if material.emissive_factor.is_finite() {
        [
            material.emissive_factor.x.max(0.0),
            material.emissive_factor.y.max(0.0),
            material.emissive_factor.z.max(0.0),
        ]
    } else {
        warnings.push(
            "invalid_material_value",
            format!(
                "material {} has a non-finite emissive factor; using zero",
                index.unwrap_or(0)
            ),
        );
        [0.0; 3]
    };

    let has_texture = material.base_color_texture.is_some()
        || material.metallic_roughness_texture.is_some()
        || material.normal_texture.is_some()
        || material.occlusion_texture.is_some()
        || material.emissive_texture.is_some();
    if has_texture {
        warnings.push(
            "gpu_textures_ignored",
            format!(
                "material {} uses textures; the GPU forward renderer shades with factors only and skips texture, normal-map, occlusion, and texture-alpha data",
                index.unwrap_or(0)
            ),
        );
    }

    Ok(MaterialData {
        color,
        emissive,
        alpha_cutoff,
        metallic: clamp_factor(material.metallic_factor),
        roughness: clamp_factor(material.roughness_factor),
        blend,
        double_sided: material.double_sided,
    })
}

fn clamp_factor(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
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

fn resolve_lights(
    scene: &Scene3D,
    instances: &[Instance],
    lighting: &Lighting,
    report: &mut RenderReport,
    warnings: &mut Warnings,
) -> Vec<GpuLight> {
    let mut lights = Vec::new();
    if lighting.use_scene_lights {
        let intensity_scale = if lighting.intensity_scale.is_finite() {
            lighting.intensity_scale.max(0.0)
        } else {
            0.0
        };
        for instance in instances {
            let Some(light_index) = scene.nodes[instance.node].light else {
                continue;
            };
            let Some(light) = scene.lights.get(light_index) else {
                warnings.push(
                    "invalid_light",
                    format!(
                        "node {} references missing light {light_index}",
                        instance.node
                    ),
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
            match light.kind {
                LightKind::Directional => {
                    let travel = instance
                        .world
                        .transform_vector(Vec3::new(0.0, 0.0, -1.0))
                        .normalize_or(Vec3::ZERO);
                    if travel.length() <= 1.0e-8 {
                        warnings.push(
                            "invalid_light",
                            format!(
                                "directional light {light_index} has a degenerate direction"
                            ),
                        );
                        continue;
                    }
                    if lights.len() >= MAX_GPU_LIGHTS {
                        report.ignored_lights += 1;
                        warnings.push(
                            "light_budget_exceeded",
                            format!(
                                "light {light_index} on node {} is ignored; the GPU renderer evaluates at most {MAX_GPU_LIGHTS} directional lights",
                                instance.node
                            ),
                        );
                        continue;
                    }
                    lights.push(GpuLight {
                        direction: travel.scale(-1.0),
                        color: Vec3::new(
                            light.color.x.max(0.0),
                            light.color.y.max(0.0),
                            light.color.z.max(0.0),
                        ),
                        intensity: light.intensity.max(0.0) * intensity_scale,
                    });
                }
                LightKind::Point => {
                    report.ignored_lights += 1;
                    warnings.push(
                        "gpu_light_type_ignored",
                        format!(
                            "light {light_index} on node {} is a point light; the GPU renderer evaluates directional lights only",
                            instance.node
                        ),
                    );
                }
                LightKind::Spot { .. } => {
                    report.ignored_lights += 1;
                    warnings.push(
                        "gpu_light_type_ignored",
                        format!(
                            "light {light_index} on node {} is a spot light; the GPU renderer evaluates directional lights only",
                            instance.node
                        ),
                    );
                }
            }
        }
    }

    if lights.is_empty() {
        if let Some(key) = lighting.key_light {
            let direction = key.direction.scale(-1.0).normalize_or(Vec3::ZERO);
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
                lights.push(GpuLight {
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

    report.directional_lights = lights.len();
    lights
}

fn build_uniform(
    view_projection: Mat4,
    eye: Vec3,
    lighting: &Lighting,
    lights: &[GpuLight],
) -> SceneUniform {
    let mut uniform = SceneUniform {
        view_projection: view_projection.to_cols_array_2d(),
        eye_position: [eye.x, eye.y, eye.z, 1.0],
        ambient: [
            finite_non_negative(lighting.ambient.r),
            finite_non_negative(lighting.ambient.g),
            finite_non_negative(lighting.ambient.b),
            1.0,
        ],
        light_count: lights.len().min(MAX_GPU_LIGHTS) as u32,
        _pad0: 0,
        _pad1: 0,
        _pad2: 0,
        light_directions: [[0.0; 4]; MAX_GPU_LIGHTS],
        light_colors: [[0.0; 4]; MAX_GPU_LIGHTS],
    };
    for ((directions, colors), light) in uniform
        .light_directions
        .iter_mut()
        .zip(uniform.light_colors.iter_mut())
        .zip(lights.iter().take(MAX_GPU_LIGHTS))
    {
        *directions = [
            light.direction.x,
            light.direction.y,
            light.direction.z,
            light.intensity,
        ];
        *colors = [light.color.x, light.color.y, light.color.z, 1.0];
    }
    uniform
}

fn finite_non_negative(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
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

/// The GPU target stores premultiplied values so blending composes correctly.
/// The CPU rasterizer stores premultiplied linear values and un-premultiplies
/// once before encoding sRGB; mirror that here after readback so both backends
/// expose straight-alpha frames.
fn unpremultiply_pixels(pixels: &mut [u8]) {
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha_byte = pixel[3];
        if alpha_byte == 0 || alpha_byte == 255 {
            continue;
        }
        let alpha = f32::from(alpha_byte) / 255.0;
        let premultiplied = Color::from_srgba8(pixel[0], pixel[1], pixel[2], alpha_byte);
        let straight = Color::new(
            premultiplied.r / alpha,
            premultiplied.g / alpha,
            premultiplied.b / alpha,
            alpha,
        );
        pixel.copy_from_slice(&straight.to_srgba8());
    }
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
    use super::{SceneUniform, SceneVertex, align_to};

    #[test]
    fn vertex_layout_matches_the_wgsl_attributes() {
        assert_eq!(std::mem::size_of::<SceneVertex>(), 64);
        assert_eq!(std::mem::size_of::<SceneUniform>(), 368);
        assert_eq!(align_to(4, 256), 256);
        assert_eq!(align_to(512, 256), 512);
    }
}