//! Headless wgpu renderer for the complete 2D display-list feature set.
//!
//! The GPU path runs every pass through a small set of full-screen WGSL
//! shaders over linear straight-alpha \`RGBA16F\` working textures and a final
//! \`RGBA8Srgb\` conversion pass:
//!
//! * solid and rounded shapes, ellipses, inside strokes, gradients (linear and
//!   radial with resolved stop interpolation), images, and vector path fills
//!   and centered strokes, using the same analytic coverage and affine rules
//!   as the CPU reference;
//! * target-space clips, layer masks (rounded rect, ellipse, and polygon with
//!   feather/invert/opacity and add/subtract/intersect combination), and
//!   paint groups with offscreen compositing and opacity;
//! * non-normal blend modes (multiply, screen, add, overlay) through the same
//!   straight-alpha compositing equations as the CPU reference;
//! * bounded offscreen effect passes for blur, glow, shadow, and color adjust
//!   in declaration order, including nested masks/groups/effects. Effect
//!   scratch textures cover the deterministic layer content support expanded
//!   by the exact kernel reach (with the same one-pixel right/bottom tail
//!   extension and target-edge clamping as the CPU bounded path).
//! * per-node plugin effects applied after native effects in declaration
//!   order: only the layer's current bounded scratch texture region is read
//!   back tightly, converted to the CPU-identical sRGB premultiplied RGBA8
//!   host frame, and the host result is uploaded back into a same-region GPU
//!   texture so native/plugin chains and compositing stay on the GPU path.
//! * region-limited rendering through [`GpuRenderer::render_region`]: canvas,
//!   final, and readback resources are sized to the requested pixel rectangle
//!   while shaders evaluate absolute target coordinates; bounded effect
//!   scratch keeps content-plus-reach bounds and nested full-target effect
//!   groups use a full-target scratch before compositing only the region.
//!
//! The renderer never silently skips content. Genuinely unsupported inputs
//! (for example data textures that exceed the device's texture limits, more
//! than 64 masks on one layer, or GPU validation failures) return an explicit
//! [\`RenderError::Gpu\`]; the top-level [\`crate::Renderer\`] then reports a
//! machine-readable \`gpu_cpu_fallback\` warning and produces the CPU reference
//! frame. Numerical differences from the CPU reference come from half-float
//! intermediate storage, hardware shader math, and hardware sRGB conversion;
//! they are deterministic on a fixed adapter/driver and stay within a few
//! 8-bit code values.

use std::borrow::Cow;

use bytemuck::{Pod, Zeroable};
use ninocut_core::{BlendMode, Color, NodeId, Rect};
use wgpu::util::DeviceExt;

use crate::display::{
    Affine, DisplayList, FillRule, Gradient, GradientGeometry, GradientShape, Layer, LayerContent,
    LayerEffect, LayerMask, LayerPluginEffect, MaskCombine, MaskShape, MatteMode, Paint,
    PathShape, RadialShape, StrokeShape,
};
use crate::{
    blur_reach_pixels, plugin_effect_padding_pixels, premultiply_linear_pixel,
    quantize_shadow_offset, Frame, LinearFrame, PixelRect,
    ANALYTIC_COVERAGE_AA_REACH as COVERAGE_AA_REACH,
    PluginEffectContext, PluginEffectHost, RenderError, RenderResult, MAX_BLUR_RADIUS,
};

const INTERMEDIATE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const DATA_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
const FINAL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const MAX_GPU_GROUP_DEPTH: usize = 8;
const MAX_BOX_RADIUS: u32 = 64;
const MAX_DATA_WIDTH: u32 = 1024;

const BLEND_NORMAL: u32 = 0;
const BLEND_MULTIPLY: u32 = 1;
const BLEND_SCREEN: u32 = 2;
const BLEND_ADD: u32 = 3;
const BLEND_OVERLAY: u32 = 4;

const SHAPE_ROUNDED_BOX: u32 = 0;
const SHAPE_ELLIPSE: u32 = 1;
const SHAPE_PATH_FILL: u32 = 2;
const SHAPE_PATH_STROKE: u32 = 3;

const PAINT_SOLID: u32 = 0;
const PAINT_GRADIENT: u32 = 1;
const PAINT_IMAGE: u32 = 2;

/// Shared uniform layout for every shader pass. All fields are \`vec4\` blocks
/// so the Rust and WGSL layouts match exactly; unused fields are zeroed.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct ShaderUniform {
    region: [f32; 4],
    target_info: [f32; 4],
    bounds: [f32; 4],
    color: [f32; 4],
    inv_m: [f32; 4],
    inv_t: [f32; 4],
    clip: [f32; 4],
    params: [f32; 4],
    gradient: [f32; 4],
    source_region: [f32; 4],
    target_region: [f32; 4],
    support: [f32; 4],
    flags_f: [f32; 4],
    flags_u: [u32; 4],
    flags_u2: [u32; 4],
    flags_u3: [u32; 4],
    flags_u4: [u32; 4],
    local_clip: [f32; 4],
    local_clip_radii: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PipelineKind {
    Fill,
    Paint,
    Composite,
    Premultiply,
    BlurH,
    BlurV,
    Unpremultiply,
    ExtractAlpha,
    ColorAdjust,
    Glow,
    Shadow,
    Mask,
    Matte,
    Final,
}

struct GpuTexture {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    region: PixelRect,
}

#[derive(Default)]
struct Arena {
    textures: Vec<GpuTexture>,
    buffers: Vec<wgpu::Buffer>,
    bind_groups: Vec<wgpu::BindGroup>,
}

#[derive(Debug)]
pub struct GpuRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    fill_pipeline: wgpu::RenderPipeline,
    paint_pipeline: wgpu::RenderPipeline,
    composite_pipeline: wgpu::RenderPipeline,
    premultiply_pipeline: wgpu::RenderPipeline,
    blur_h_pipeline: wgpu::RenderPipeline,
    blur_v_pipeline: wgpu::RenderPipeline,
    unpremultiply_pipeline: wgpu::RenderPipeline,
    extract_alpha_pipeline: wgpu::RenderPipeline,
    color_adjust_pipeline: wgpu::RenderPipeline,
    glow_pipeline: wgpu::RenderPipeline,
    shadow_pipeline: wgpu::RenderPipeline,
    mask_pipeline: wgpu::RenderPipeline,
    matte_pipeline: wgpu::RenderPipeline,
    final_pipeline: wgpu::RenderPipeline,
    dummy_view: wgpu::TextureView,
    _dummy_texture: wgpu::Texture,
    adapter_name: String,
}

impl GpuRenderer {
    pub fn new() -> RenderResult<Self> {
        pollster::block_on(Self::new_async())
    }

    async fn new_async() -> RenderResult<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12 | wgpu::Backends::VULKAN,
            ..Default::default()
        });
        let requested = std::env::var("NINOCUT_GPU_ADAPTER").ok();
        let adapter = if let Some(requested) = requested.as_deref() {
            let adapters = instance.enumerate_adapters(
                wgpu::Backends::DX12 | wgpu::Backends::VULKAN,
            );
            let index = requested.parse::<usize>().ok();
            adapters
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
                .ok_or_else(|| {
                    RenderError::gpu(format!(
                        "NINOCUT_GPU_ADAPTER={requested} matched no adapter"
                    ))
                })?
        } else {
            match instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                })
                .await
            {
                Some(adapter) => adapter,
                None => instance
                    .request_adapter(&wgpu::RequestAdapterOptions {
                        power_preference: wgpu::PowerPreference::HighPerformance,
                        compatible_surface: None,
                        force_fallback_adapter: true,
                    })
                    .await
                    .ok_or_else(|| RenderError::gpu("no suitable GPU adapter found"))?,
            }
        };

        let info = adapter.get_info();
        let (device, queue) = adapter
            .request_device(
                &wgpu::DeviceDescriptor {
                    label: Some("ninocut render device"),
                    required_features: wgpu::Features::empty(),
                    required_limits: wgpu::Limits::downlevel_defaults(),
                },
                None,
            )
            .await
            .map_err(|error| RenderError::gpu(format!("device creation failed: {error}")))?;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ninocut 2d shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("shader.wgsl"))),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ninocut pass bind group layout"),
            entries: &[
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
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ninocut pass pipeline layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        let fill_pipeline = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            "ninocut fill pipeline",
            "fs_fill",
            INTERMEDIATE_FORMAT,
        );
        let paint_pipeline = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            "ninocut paint pipeline",
            "fs_paint",
            INTERMEDIATE_FORMAT,
        );
        let composite_pipeline = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            "ninocut composite pipeline",
            "fs_composite",
            INTERMEDIATE_FORMAT,
        );
        let premultiply_pipeline = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            "ninocut premultiply pipeline",
            "fs_premultiply",
            INTERMEDIATE_FORMAT,
        );
        let blur_h_pipeline = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            "ninocut blur h pipeline",
            "fs_blur_h",
            INTERMEDIATE_FORMAT,
        );
        let blur_v_pipeline = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            "ninocut blur v pipeline",
            "fs_blur_v",
            INTERMEDIATE_FORMAT,
        );
        let unpremultiply_pipeline = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            "ninocut unpremultiply pipeline",
            "fs_unpremultiply",
            INTERMEDIATE_FORMAT,
        );
        let extract_alpha_pipeline = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            "ninocut alpha extract pipeline",
            "fs_extract_alpha",
            INTERMEDIATE_FORMAT,
        );
        let color_adjust_pipeline = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            "ninocut color adjust pipeline",
            "fs_color_adjust",
            INTERMEDIATE_FORMAT,
        );
        let glow_pipeline = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            "ninocut glow pipeline",
            "fs_glow",
            INTERMEDIATE_FORMAT,
        );
        let shadow_pipeline = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            "ninocut shadow pipeline",
            "fs_shadow",
            INTERMEDIATE_FORMAT,
        );
        let mask_pipeline = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            "ninocut mask pipeline",
            "fs_mask",
            INTERMEDIATE_FORMAT,
        );
        let matte_pipeline = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            "ninocut matte pipeline",
            "fs_matte",
            INTERMEDIATE_FORMAT,
        );
        let final_pipeline = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            "ninocut final pipeline",
            "fs_final",
            FINAL_FORMAT,
        );

        let dummy_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ninocut dummy data texture"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DATA_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let dummy_bytes = vec![0u8; 256];
        queue.write_texture(
            wgpu::ImageCopyTexture {
                texture: &dummy_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &dummy_bytes,
            wgpu::ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(256),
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
            device,
            queue,
            fill_pipeline,
            paint_pipeline,
            composite_pipeline,
            premultiply_pipeline,
            blur_h_pipeline,
            blur_v_pipeline,
            unpremultiply_pipeline,
            extract_alpha_pipeline,
            color_adjust_pipeline,
            glow_pipeline,
            shadow_pipeline,
            mask_pipeline,
            matte_pipeline,
            final_pipeline,
            dummy_view,
            _dummy_texture: dummy_texture,
            adapter_name: format!("{} ({:?})", info.name, info.backend),
        })
    }

    #[must_use]
    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    pub fn render(&self, display: &DisplayList) -> RenderResult<Frame> {
        self.render_with_plugins(display, None)
    }

    /// Render the complete target with an optional plugin effect host.
    pub fn render_with_plugins(
        &self,
        display: &DisplayList,
        plugins: Option<&dyn PluginEffectHost>,
    ) -> RenderResult<Frame> {
        let width = display.target.width;
        let height = display.target.height;
        if width == 0 || height == 0 {
            return Err(RenderError::invalid("render target must not be empty"));
        }
        self.render_pixels(display, PixelRect::full(width, height), plugins)
    }

    /// Render the complete target as a linear premultiplied RGBA float frame
    /// with an optional plugin effect host. Reads back the linear `RGBA16F`
    /// working canvas and premultiplies it on the CPU.
    pub fn render_linear_with_plugins(
        &self,
        display: &DisplayList,
        plugins: Option<&dyn PluginEffectHost>,
    ) -> RenderResult<LinearFrame> {
        let width = display.target.width;
        let height = display.target.height;
        if width == 0 || height == 0 {
            return Err(RenderError::invalid("render target must not be empty"));
        }
        self.render_linear_pixels(display, PixelRect::full(width, height), plugins)
    }

    /// Render only the pixels inside `region`.
    ///
    /// The GPU path renders into region-sized canvas/final textures and reads
    /// back only the region. Shader passes still evaluate in absolute target
    /// coordinates, so the result matches cropping a full GPU render exactly on
    /// a fixed adapter/driver. Bounded effects keep their content-plus-reach
    /// scratch region; nested effect groups whose scratch is classified as
    /// full-target still allocate a full-target scratch buffer, then composite
    /// only the requested region. Plugin effects use the same scratch-region
    /// readback/upload path as full renders, so their host frames and region
    /// crops match the full GPU render.
    pub fn render_region(
        &self,
        display: &DisplayList,
        region: PixelRect,
    ) -> RenderResult<Frame> {
        self.render_region_with_plugins(display, region, None)
    }

    /// Region-render with an optional plugin effect host.
    pub fn render_region_with_plugins(
        &self,
        display: &DisplayList,
        region: PixelRect,
        plugins: Option<&dyn PluginEffectHost>,
    ) -> RenderResult<Frame> {
        let width = display.target.width;
        let height = display.target.height;
        if width == 0 || height == 0 {
            return Err(RenderError::invalid("render target must not be empty"));
        }
        if region.is_empty() {
            return Err(RenderError::invalid("render region must not be empty"));
        }
        if region.right() > width || region.bottom() > height {
            return Err(RenderError::invalid(format!(
                "render region {}x{}+{}+{} exceeds the {}x{} target",
                region.width, region.height, region.x, region.y, width, height
            )));
        }
        self.render_pixels(display, region, plugins)
    }

    fn render_pixels(
        &self,
        display: &DisplayList,
        region: PixelRect,
        plugins: Option<&dyn PluginEffectHost>,
    ) -> RenderResult<Frame> {
        if display.has_plugin_effects() && plugins.is_none() {
            return Err(RenderError::invalid(
                "display list contains plugin effects but no plugin host was provided",
            ));
        }
        let width = display.target.width;
        let height = display.target.height;
        let max_texture = self.device.limits().max_texture_dimension_2d;
        if width > max_texture || height > max_texture {
            return Err(RenderError::gpu(format!(
                "render target {width}x{height} exceeds GPU texture dimension limit {max_texture}"
            )));
        }
        if std::mem::size_of::<ShaderUniform>() as u64
            > u64::from(self.device.limits().max_uniform_buffer_binding_size)
        {
            return Err(RenderError::gpu(
                "shader uniform exceeds GPU uniform binding limit",
            ));
        }

        let mut state = RenderState::new(
            self,
            "ninocut render encoder",
            width,
            height,
            display.frame_index,
            plugins,
        );
        let mut canvas = state.fill(
            "background",
            region,
            display.target.background.to_array(),
        );
        for layer in &display.layers {
            canvas = state.render_layer(layer, canvas, 0)?;
        }
        let uniform = ShaderUniform::zeroed();
        let final_texture =
            self.create_render_texture("final target", FINAL_FORMAT, region);
        let final_index = state.run_pass(
            "final",
            PipelineKind::Final,
            &uniform,
            [Some(canvas), None, None],
            final_texture,
        );

        let RenderState {
            mut encoder,
            arena,
            ..
        } = state;

        let readback_width = region.width;
        let readback_height = region.height;
        let padded_bytes_per_row = align_to(readback_width * 4, 256);
        let output_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ninocut readback buffer"),
            size: u64::from(padded_bytes_per_row) * u64::from(readback_height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::ImageCopyTexture {
                texture: &arena.textures[final_index].texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::ImageCopyBuffer {
                buffer: &output_buffer,
                layout: wgpu::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(readback_height),
                },
            },
            wgpu::Extent3d {
                width: readback_width,
                height: readback_height,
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
            .map_err(|error| RenderError::gpu(format!("readback channel failed: {error}")))?
            .map_err(|error| RenderError::gpu(format!("readback mapping failed: {error}")))?;

        let data = slice.get_mapped_range();
        let mut pixels = Vec::with_capacity(
            readback_width as usize * readback_height as usize * 4,
        );
        for row in 0..readback_height as usize {
            let start = row * padded_bytes_per_row as usize;
            let end = start + readback_width as usize * 4;
            pixels.extend_from_slice(&data[start..end]);
        }
        drop(data);
        output_buffer.unmap();
        drop(arena);

        Frame::from_rgba8(readback_width, readback_height, pixels)
    }

    fn render_linear_pixels(
        &self,
        display: &DisplayList,
        region: PixelRect,
        plugins: Option<&dyn PluginEffectHost>,
    ) -> RenderResult<LinearFrame> {
        if display.has_plugin_effects() && plugins.is_none() {
            return Err(RenderError::invalid(
                "display list contains plugin effects but no plugin host was provided",
            ));
        }
        let width = display.target.width;
        let height = display.target.height;
        let max_texture = self.device.limits().max_texture_dimension_2d;
        if width > max_texture || height > max_texture {
            return Err(RenderError::gpu(format!(
                "render target {width}x{height} exceeds GPU texture dimension limit {max_texture}"
            )));
        }
        if std::mem::size_of::<ShaderUniform>() as u64
            > u64::from(self.device.limits().max_uniform_buffer_binding_size)
        {
            return Err(RenderError::gpu(
                "shader uniform exceeds GPU uniform binding limit",
            ));
        }

        let mut state = RenderState::new(
            self,
            "ninocut linear render encoder",
            width,
            height,
            display.frame_index,
            plugins,
        );
        let mut canvas = state.fill(
            "background",
            region,
            display.target.background.to_array(),
        );
        for layer in &display.layers {
            canvas = state.render_layer(layer, canvas, 0)?;
        }
        let RenderState {
            mut encoder,
            arena,
            ..
        } = state;

        let readback_width = region.width;
        let readback_height = region.height;
        let padded_bytes_per_row = align_to(readback_width * 8, 256);
        let output_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ninocut linear readback buffer"),
            size: u64::from(padded_bytes_per_row) * u64::from(readback_height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::ImageCopyTexture {
                texture: &arena.textures[canvas].texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::ImageCopyBuffer {
                buffer: &output_buffer,
                layout: wgpu::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(readback_height),
                },
            },
            wgpu::Extent3d {
                width: readback_width,
                height: readback_height,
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
            .map_err(|error| RenderError::gpu(format!("readback channel failed: {error}")))?
            .map_err(|error| RenderError::gpu(format!("readback mapping failed: {error}")))?;

        let data = slice.get_mapped_range();
        let mut pixels = Vec::with_capacity(readback_width as usize * readback_height as usize);
        for row in 0..readback_height as usize {
            let start = row * padded_bytes_per_row as usize;
            let row_bytes = &data[start..start + readback_width as usize * 8];
            for texel in row_bytes.chunks_exact(8) {
                let red = f16_bits_to_f32(u16::from_le_bytes([texel[0], texel[1]]));
                let green = f16_bits_to_f32(u16::from_le_bytes([texel[2], texel[3]]));
                let blue = f16_bits_to_f32(u16::from_le_bytes([texel[4], texel[5]]));
                let alpha = f16_bits_to_f32(u16::from_le_bytes([texel[6], texel[7]]));
                pixels.push(premultiply_linear_pixel([red, green, blue, alpha]));
            }
        }
        drop(data);
        output_buffer.unmap();
        drop(arena);

        LinearFrame::from_premultiplied(readback_width, readback_height, pixels)
    }

    fn create_render_texture(
        &self,
        label: &str,
        format: wgpu::TextureFormat,
        region: PixelRect,
    ) -> GpuTexture {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: region.width,
                height: region.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        GpuTexture {
            texture,
            view,
            region,
        }
    }

    fn upload_rgba32f(
        &self,
        label: &str,
        width: u32,
        height: u32,
        data: &[[f32; 4]],
    ) -> RenderResult<wgpu::Texture> {
        let max_texture = self.device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 {
            return Err(RenderError::gpu(format!(
                "{label} data texture must not be empty"
            )));
        }
        if width > max_texture || height > max_texture {
            return Err(RenderError::gpu(format!(
                "{label} data texture {width}x{height} exceeds GPU texture dimension limit {max_texture}"
            )));
        }
        let expected = usize::try_from(width)
            .ok()
            .and_then(|width| {
                usize::try_from(height)
                    .ok()
                    .and_then(|height| width.checked_mul(height))
            })
            .ok_or_else(|| RenderError::gpu(format!("{label} data texture is too large")))?;
        if data.len() != expected {
            return Err(RenderError::gpu(format!(
                "{label} data texture expected {expected} texels, got {}",
                data.len()
            )));
        }
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DATA_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let row_bytes = width as usize * 16;
        let padded = align_to(width * 16, 256) as usize;
        let bytes: Cow<'_, [u8]> = if row_bytes == padded {
            let raw: &[u8] = bytemuck::cast_slice(data);
            Cow::Borrowed(raw)
        } else {
            let mut bytes = vec![0u8; padded * height as usize];
            for row in 0..height as usize {
                let source = &data[row * width as usize..(row + 1) * width as usize];
                let destination = &mut bytes[row * padded..row * padded + row_bytes];
                destination.copy_from_slice(bytemuck::cast_slice(source));
            }
            Cow::Owned(bytes)
        };
        self.queue.write_texture(
            wgpu::ImageCopyTexture {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(padded as u32),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        Ok(texture)
    }

    #[allow(clippy::too_many_arguments)]
    fn record_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        arena: &mut Arena,
        label: &str,
        pipeline: &wgpu::RenderPipeline,
        uniform: &ShaderUniform,
        inputs: [Option<usize>; 3],
        output: GpuTexture,
    ) -> usize {
        let buffer = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytemuck::bytes_of(uniform),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bind_group = {
            let view_a = match inputs[0] {
                Some(index) => &arena.textures[index].view,
                None => &self.dummy_view,
            };
            let view_b = match inputs[1] {
                Some(index) => &arena.textures[index].view,
                None => &self.dummy_view,
            };
            let view_c = match inputs[2] {
                Some(index) => &arena.textures[index].view,
                None => &self.dummy_view,
            };
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ninocut pass bind group"),
                layout: &self.mask_pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(view_a),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(view_b),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(view_c),
                    },
                ],
            })
        };
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &output.view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        arena.buffers.push(buffer);
        arena.bind_groups.push(bind_group);
        let index = arena.textures.len();
        arena.textures.push(output);
        index
    }
}

fn create_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    label: &str,
    entry_point: &str,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: "vs_fullscreen",
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point,
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
    })
}

struct RenderState<'a, 'p> {
    renderer: &'a GpuRenderer,
    encoder: wgpu::CommandEncoder,
    arena: Arena,
    target_width: u32,
    target_height: u32,
    frame_index: u64,
    plugins: Option<&'p dyn PluginEffectHost>,
}

impl<'a, 'p> RenderState<'a, 'p> {
    fn new(
        renderer: &'a GpuRenderer,
        label: &str,
        target_width: u32,
        target_height: u32,
        frame_index: u64,
        plugins: Option<&'p dyn PluginEffectHost>,
    ) -> Self {
        let encoder = renderer
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some(label),
            });
        Self {
            renderer,
            encoder,
            arena: Arena::default(),
            target_width,
            target_height,
            frame_index,
            plugins,
        }
    }

    fn run_pass(
        &mut self,
        label: &str,
        kind: PipelineKind,
        uniform: &ShaderUniform,
        inputs: [Option<usize>; 3],
        output: GpuTexture,
    ) -> usize {
        let renderer = self.renderer;
        let pipeline = match kind {
            PipelineKind::Fill => &renderer.fill_pipeline,
            PipelineKind::Paint => &renderer.paint_pipeline,
            PipelineKind::Composite => &renderer.composite_pipeline,
            PipelineKind::Premultiply => &renderer.premultiply_pipeline,
            PipelineKind::BlurH => &renderer.blur_h_pipeline,
            PipelineKind::BlurV => &renderer.blur_v_pipeline,
            PipelineKind::Unpremultiply => &renderer.unpremultiply_pipeline,
            PipelineKind::ExtractAlpha => &renderer.extract_alpha_pipeline,
            PipelineKind::ColorAdjust => &renderer.color_adjust_pipeline,
            PipelineKind::Glow => &renderer.glow_pipeline,
            PipelineKind::Shadow => &renderer.shadow_pipeline,
            PipelineKind::Mask => &renderer.mask_pipeline,
            PipelineKind::Matte => &renderer.matte_pipeline,
            PipelineKind::Final => &renderer.final_pipeline,
        };
        renderer.record_pass(
            &mut self.encoder,
            &mut self.arena,
            label,
            pipeline,
            uniform,
            inputs,
            output,
        )
    }

    fn fill(&mut self, label: &str, region: PixelRect, color: [f32; 4]) -> usize {
        let mut uniform = ShaderUniform::zeroed();
        uniform.color = color;
        let output =
            self.renderer
                .create_render_texture(label, INTERMEDIATE_FORMAT, region);
        self.run_pass(
            label,
            PipelineKind::Fill,
            &uniform,
            [None, None, None],
            output,
        )
    }

    fn add_data_texture(
        &mut self,
        label: &str,
        width: u32,
        height: u32,
        data: &[[f32; 4]],
    ) -> RenderResult<usize> {
        let texture = self.renderer.upload_rgba32f(label, width, height, data)?;
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let index = self.arena.textures.len();
        self.arena.textures.push(GpuTexture {
            texture,
            view,
            region: PixelRect::new(0, 0, width, height),
        });
        Ok(index)
    }

    fn data_texture_dims(
        &self,
        label: &str,
        count: usize,
    ) -> RenderResult<(u32, u32)> {
        let count = u32::try_from(count)
            .map_err(|_| RenderError::gpu(format!("{label} count exceeds GPU limits")))?;
        if count == 0 {
            return Ok((1, 1));
        }
        let max_dimension = self.renderer.device.limits().max_texture_dimension_2d;
        let width = count.min(MAX_DATA_WIDTH).min(max_dimension).max(1);
        let height = count.div_ceil(width);
        if height > max_dimension {
            return Err(RenderError::gpu(format!(
                "{label} requires {count} texels, exceeding GPU data texture limit {max_dimension}"
            )));
        }
        Ok((width, height))
    }

    fn run_same_region_pass(
        &mut self,
        label: &str,
        kind: PipelineKind,
        uniform: &ShaderUniform,
        texture_a: usize,
        texture_b: Option<usize>,
        texture_c: Option<usize>,
    ) -> usize {
        let region = self.arena.textures[texture_a].region;
        let output =
            self.renderer
                .create_render_texture(label, INTERMEDIATE_FORMAT, region);
        self.run_pass(
            label,
            kind,
            uniform,
            [Some(texture_a), texture_b, texture_c],
            output,
        )
    }

    fn render_layer(
        &mut self,
        layer: &Layer,
        canvas: usize,
        depth: usize,
    ) -> RenderResult<usize> {
        if !layer.visible || depth > MAX_GPU_GROUP_DEPTH {
            return Ok(canvas);
        }
        if !layer.opacity.is_finite() || layer.opacity <= 0.0 {
            return Ok(canvas);
        }
        if let Some(clip) = layer.clip {
            if !rect_is_finite(clip) {
                return Ok(canvas);
            }
        }
        let opacity = layer.opacity.clamp(0.0, 1.0);
        let has_native_effects = !layer.effects.is_empty();
        let has_plugin_effects = !layer.plugin_effects.is_empty();
        let has_effects = has_native_effects || has_plugin_effects;
        let is_group = matches!(layer.content, LayerContent::Group(_));
        let flatten = is_group
            && !has_effects
            && layer.masks.is_empty()
            && layer.matte.is_none()
            && layer.clip.is_none()
            && layer.blend == BlendMode::Normal
            && (layer.opacity - 1.0).abs() <= 1.0e-4
            && !layer.subtree_has_non_normal_blend();
        let offscreen = has_effects
            || !layer.masks.is_empty()
            || layer.matte.is_some()
            || (is_group && !flatten);
        if !offscreen {
            if let LayerContent::Group(children) = &layer.content {
                let mut current = canvas;
                for child in children {
                    current = self.render_layer(child, current, depth + 1)?;
                }
                return Ok(current);
            }
            return self.paint_content(layer, canvas, opacity);
        }

        let bounded_support = if has_effects {
            match layer_pre_clip_bounds(layer, depth, self.target_width, self.target_height) {
                LayerBounds::Empty => return Ok(canvas),
                LayerBounds::Bounded(region) => Some(region),
                LayerBounds::FullTarget => None,
            }
        } else {
            None
        };
        let scratch_region = match bounded_support {
            Some(region) => {
                if has_native_effects {
                    extend_effect_scratch_region(region, self.target_width, self.target_height)
                } else {
                    region
                }
            }
            None if has_effects => {
                // Unbounded effect support (for example a group containing
                // nested effect groups) needs the whole target even when the
                // final compositing canvas is a requested sub-region, so
                // box-blur tails at the target's right/bottom edges match the
                // full-target render.
                PixelRect::full(self.target_width, self.target_height)
            }
            None => self.arena.textures[canvas].region,
        };
        let mut scratch = self.fill("scratch", scratch_region, [0.0, 0.0, 0.0, 0.0]);
        match &layer.content {
            LayerContent::Group(children) => {
                for child in children {
                    scratch = self.render_layer(child, scratch, depth + 1)?;
                }
            }
            _ => {
                scratch = self.paint_content(layer, scratch, 1.0)?;
            }
        }
        if !layer.masks.is_empty() {
            scratch = self.apply_masks(scratch, &layer.masks)?;
        }
        if let Some(matte) = &layer.matte {
            let matte_region = self.arena.textures[scratch].region;
            let mut matte_canvas = self.fill("matte", matte_region, [0.0, 0.0, 0.0, 0.0]);
            for matte_layer in &matte.layers {
                matte_canvas = self.render_layer(matte_layer, matte_canvas, depth + 1)?;
            }
            scratch = self.apply_matte(scratch, matte_canvas, matte.mode)?;
        }
        if has_native_effects {
            scratch = self.apply_effects(scratch, &layer.effects)?;
        }
        if has_plugin_effects {
            let frame_index = self.frame_index;
            let plugins = self.plugins;
            scratch = self.apply_plugin_effects(
                scratch,
                &layer.plugin_effects,
                &layer.id,
                frame_index,
                plugins,
            )?;
        }
        self.composite_offscreen(canvas, scratch, layer, opacity, bounded_support)
    }

    fn paint_content(
        &mut self,
        layer: &Layer,
        canvas: usize,
        opacity: f32,
    ) -> RenderResult<usize> {
        match &layer.content {
            LayerContent::PathFill { shape, paint } => {
                return self.paint_path_layer(layer, shape, None, paint, canvas, opacity);
            }
            LayerContent::PathStroke { shape, width, paint } => {
                return self.paint_path_layer(
                    layer,
                    shape,
                    Some(*width),
                    paint,
                    canvas,
                    opacity,
                );
            }
            _ => {}
        }
        let bounds = layer.bounds;
        if !rect_is_finite(bounds) || !(bounds.width > 0.0) || !(bounds.height > 0.0) {
            return Ok(canvas);
        }
        let Some(placement) = Placement::new(bounds, layer.transform, layer.affine) else {
            return Ok(canvas);
        };
        let target_region = self.arena.textures[canvas].region;
        let bounds_aabb = placement.aabb(bounds);
        if pixel_bounds(bounds_aabb, target_region).is_none() {
            return Ok(canvas);
        }

        let mut shape_kind = SHAPE_ROUNDED_BOX;
        let mut radius = 0.0f32;
        let mut stroke_width = 0.0f32;
        let mut color = Color::WHITE;
        let mut paint_kind = PAINT_SOLID;
        let mut gradient: Option<&Gradient> = None;
        let mut image_frame: Option<&std::sync::Arc<Frame>> = None;
        let mut image_clip = None;
        match &layer.content {
            LayerContent::Solid(fill) => {
                color = sanitize_color(*fill);
            }
            LayerContent::RoundedRect { fill, radius: r } => {
                color = sanitize_color(*fill);
                radius = sanitize_radius(*r);
            }
            LayerContent::Ellipse { fill } => {
                color = sanitize_color(*fill);
                shape_kind = SHAPE_ELLIPSE;
            }
            LayerContent::Stroke {
                color: stroke_color,
                width,
                shape,
            } => {
                if !width.is_finite() || *width <= 0.0 {
                    return Ok(canvas);
                }
                color = sanitize_color(*stroke_color);
                stroke_width = *width;
                match shape {
                    StrokeShape::RoundedRect { radius: r } => {
                        radius = sanitize_radius(*r);
                    }
                    StrokeShape::Ellipse => {
                        shape_kind = SHAPE_ELLIPSE;
                    }
                }
            }
            LayerContent::Gradient(layer_gradient) => {
                shape_kind = match layer_gradient.shape {
                    GradientShape::RoundedRect => SHAPE_ROUNDED_BOX,
                    GradientShape::Ellipse => SHAPE_ELLIPSE,
                };
                radius = sanitize_radius(layer_gradient.radius);
                paint_kind = PAINT_GRADIENT;
                gradient = Some(layer_gradient);
            }
            LayerContent::GradientStroke {
                gradient: layer_gradient,
                width,
                shape,
            } => {
                if !width.is_finite() || *width <= 0.0 {
                    return Ok(canvas);
                }
                stroke_width = *width;
                match shape {
                    StrokeShape::RoundedRect { radius: r } => {
                        radius = sanitize_radius(*r);
                    }
                    StrokeShape::Ellipse => {
                        shape_kind = SHAPE_ELLIPSE;
                    }
                }
                paint_kind = PAINT_GRADIENT;
                gradient = Some(layer_gradient);
            }
            LayerContent::Image { frame, clip } => {
                paint_kind = PAINT_IMAGE;
                image_frame = Some(frame);
                image_clip = *clip;
            }
            LayerContent::PathFill { .. }
            | LayerContent::PathStroke { .. }
            | LayerContent::Group(_) => return Ok(canvas),
        }

        let mut uniform = ShaderUniform::zeroed();
        apply_paint_uniform_base(
            &mut uniform,
            target_region,
            bounds,
            placement.inverse,
            layer,
            opacity,
            radius,
            stroke_width,
            color,
            shape_kind,
            paint_kind,
        );
        if let Some(clip) = image_clip {
            uniform.local_clip = [
                clip.bounds.x,
                clip.bounds.y,
                clip.bounds.width,
                clip.bounds.height,
            ];
            uniform.local_clip_radii = [
                clip.corner_radii.top_left,
                clip.corner_radii.top_right,
                clip.corner_radii.bottom_right,
                clip.corner_radii.bottom_left,
            ];
            uniform.flags_u4[1] = 1;
        }

        let mut data_texture = None;
        if let Some(layer_gradient) = gradient {
            let Some((stops_texture, stop_count, geometry)) =
                self.upload_gradient(layer_gradient)?
            else {
                return Ok(canvas);
            };
            data_texture = Some(stops_texture);
            uniform.flags_u2[3] = stop_count;
            apply_gradient_uniform(&mut uniform, geometry);
        } else if let Some(frame) = image_frame {
            let data = frame_to_linear_texels(frame);
            let index = self.add_data_texture(
                "image data",
                frame.width(),
                frame.height(),
                &data,
            )?;
            data_texture = Some(index);
        }

        let output =
            self.renderer
                .create_render_texture("paint", INTERMEDIATE_FORMAT, target_region);
        let index = self.run_pass(
            "paint",
            PipelineKind::Paint,
            &uniform,
            [Some(canvas), None, data_texture],
            output,
        );
        Ok(index)
    }

    fn upload_gradient(
        &mut self,
        gradient: &Gradient,
    ) -> RenderResult<Option<(usize, u32, GradientGeometry)>> {
        let resolved = crate::display::resolve_gradient_stops(&gradient.stops);
        if resolved.is_empty() {
            return Ok(None);
        }
        let max_texture = self.renderer.device.limits().max_texture_dimension_2d;
        let height = (resolved.len() as u64) * 2;
        if height > u64::from(max_texture) {
            return Err(RenderError::gpu(format!(
                "gradient has {} stops, exceeding GPU data texture height limit {max_texture}",
                resolved.len()
            )));
        }
        let mut data = Vec::with_capacity(resolved.len() * 2);
        for stop in &resolved {
            let color = sanitize_gradient_color(stop.color);
            let position = stop.position.unwrap_or(0.0).clamp(0.0, 1.0);
            data.push([color.r, color.g, color.b, color.a]);
            data.push([position, 0.0, 0.0, 0.0]);
        }
        let index = self.add_data_texture(
            "gradient stops",
            1,
            height as u32,
            &data,
        )?;
        Ok(Some((index, resolved.len() as u32, gradient.geometry)))
    }

    fn paint_path_layer(
        &mut self,
        layer: &Layer,
        shape: &PathShape,
        stroke: Option<f32>,
        paint: &Paint,
        canvas: usize,
        opacity: f32,
    ) -> RenderResult<usize> {
        let bounds = layer.bounds;
        if !rect_is_finite(bounds) {
            return Ok(canvas);
        }
        let stroke_half = match stroke {
            Some(width) => {
                if !width.is_finite() || width <= 0.0 {
                    return Ok(canvas);
                }
                width * 0.5
            }
            None => 0.0,
        };
        let Some(placement) = Placement::new(bounds, layer.transform, layer.affine) else {
            return Ok(canvas);
        };
        let local_aabb = if stroke_half > 0.0 {
            Rect::new(
                bounds.x - stroke_half,
                bounds.y - stroke_half,
                bounds.width + stroke_half * 2.0,
                bounds.height + stroke_half * 2.0,
            )
        } else {
            bounds
        };
        let target_aabb = placement.aabb(local_aabb);
        let target_region = self.arena.textures[canvas].region;
        let Some((start_x, start_y, end_x, end_y)) = pixel_bounds(target_aabb, target_region) else {
            return Ok(canvas);
        };
        let segments = build_path_segments(shape, stroke);
        if segments.is_empty() {
            return Ok(canvas);
        }
        let segment_count = u32::try_from(segments.len())
            .map_err(|_| RenderError::gpu("path has too many segments for GPU"))?;
        let (segment_width, segment_height) =
            self.data_texture_dims("path segments", segments.len())?;
        let mut segment_data = segments;
        segment_data.resize((segment_width * segment_height) as usize, [0.0; 4]);
        let segment_texture = self.add_data_texture(
            "path segments",
            segment_width,
            segment_height,
            &segment_data,
        )?;

        let mut uniform = ShaderUniform::zeroed();
        let shape_kind = if stroke.is_some() {
            SHAPE_PATH_STROKE
        } else {
            SHAPE_PATH_FILL
        };
        let mut color = Color::WHITE;
        let mut paint_kind = PAINT_SOLID;
        let mut stop_count = 0u32;
        let mut gradient_geometry = None;
        let mut data_texture = None;
        match paint {
            Paint::Solid(fill) => {
                color = sanitize_color(*fill);
            }
            Paint::Gradient(layer_gradient) => {
                let Some((stops_texture, stops, geometry)) =
                    self.upload_gradient(layer_gradient)?
                else {
                    return Ok(canvas);
                };
                data_texture = Some(stops_texture);
                paint_kind = PAINT_GRADIENT;
                stop_count = stops;
                gradient_geometry = Some(geometry);
            }
        }
        apply_paint_uniform_base(
            &mut uniform,
            target_region,
            bounds,
            placement.inverse,
            layer,
            opacity,
            0.0,
            stroke.unwrap_or(0.0),
            color,
            shape_kind,
            paint_kind,
        );
        uniform.source_region = [
            start_x as f32,
            start_y as f32,
            end_x as f32,
            end_y as f32,
        ];
        uniform.flags_u2[2] = match shape.fill_rule {
            FillRule::NonZero => 0,
            FillRule::EvenOdd => 1,
        };
        uniform.flags_u2[3] = stop_count;
        if let Some(geometry) = gradient_geometry {
            apply_gradient_uniform(&mut uniform, geometry);
        }
        uniform.flags_u3[0] = segment_count;
        let output =
            self.renderer
                .create_render_texture("path paint", INTERMEDIATE_FORMAT, target_region);
        let index = self.run_pass(
            "path paint",
            PipelineKind::Paint,
            &uniform,
            [Some(canvas), Some(segment_texture), data_texture],
            output,
        );
        Ok(index)
    }

    fn apply_masks(&mut self, content: usize, masks: &[LayerMask]) -> RenderResult<usize> {
        if masks.is_empty() {
            return Ok(content);
        }
        let region = self.arena.textures[content].region;
        let mut uniform = ShaderUniform::zeroed();
        uniform.region = region_to_array(region);
        uniform.flags_u4[0] = masks.len() as u32;
        // Each mask occupies five RGBA32F texels (see single_mask_coverage in
        // shader.wgsl); polygon points are appended after the fixed mask
        // blocks and referenced by absolute texel index.
        let mut mask_texels: Vec<[f32; 4]> = vec![[0.0; 4]; masks.len() * 5];
        for (index, mask) in masks.iter().enumerate() {
            let base = index * 5;
            let (valid, inverse) = if affine_is_finite(mask.affine) {
                match mask.affine.inverse() {
                    Some(inverse) if affine_is_finite(inverse) => (true, inverse),
                    _ => (false, Affine::IDENTITY),
                }
            } else {
                (false, Affine::IDENTITY)
            };
            mask_texels[base] = [inverse.m11, inverse.m12, inverse.m21, inverse.m22];
            let opacity = if mask.opacity.is_finite() {
                mask.opacity.clamp(0.0, 1.0)
            } else {
                0.0
            };
            mask_texels[base + 1] = [inverse.tx, inverse.ty, mask.feather, opacity];
            let (kind, a, b, c, d, e) = match &mask.shape {
                MaskShape::Rect {
                    x,
                    y,
                    width,
                    height,
                    corner_radius,
                } => (
                    0.0,
                    *x,
                    *y,
                    *width,
                    *height,
                    sanitize_radius(*corner_radius),
                ),
                MaskShape::Ellipse { center, radii } => (
                    1.0,
                    center.x,
                    center.y,
                    radii.x,
                    radii.y,
                    0.0,
                ),
                MaskShape::Polygon {
                    points: polygon_points,
                } => {
                    let start = mask_texels.len();
                    for point in polygon_points {
                        mask_texels.push([point.x, point.y, 0.0, 0.0]);
                    }
                    (
                        2.0,
                        start as f32,
                        polygon_points.len() as f32,
                        0.0,
                        0.0,
                        0.0,
                    )
                }
            };
            let mode = match mask.mode {
                MaskCombine::Add => 0.0,
                MaskCombine::Subtract => 1.0,
                MaskCombine::Intersect => 2.0,
            };
            mask_texels[base + 2] = [kind, a, b, c];
            mask_texels[base + 3] = [d, e, mode, if mask.invert { 1.0 } else { 0.0 }];
            mask_texels[base + 4] = [if valid { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0];
        }
        let (width, height) = self.data_texture_dims("mask data", mask_texels.len())?;
        mask_texels.resize((width * height) as usize, [0.0; 4]);
        let data_texture = self.add_data_texture("mask data", width, height, &mask_texels)?;
        let output =
            self.renderer
                .create_render_texture("mask", INTERMEDIATE_FORMAT, region);
        let index = self.run_pass(
            "mask",
            PipelineKind::Mask,
            &uniform,
            [Some(content), Some(data_texture), None],
            output,
        );
        Ok(index)
    }

    fn apply_matte(
        &mut self,
        content: usize,
        matte: usize,
        mode: MatteMode,
    ) -> RenderResult<usize> {
        let region = self.arena.textures[content].region;
        let mut uniform = ShaderUniform::zeroed();
        uniform.flags_u[0] = match mode {
            MatteMode::Alpha => 0,
            MatteMode::Luma => 1,
            MatteMode::AlphaInverted => 2,
            MatteMode::LumaInverted => 3,
        };
        let output =
            self.renderer
                .create_render_texture("matte", INTERMEDIATE_FORMAT, region);
        Ok(self.run_pass(
            "matte",
            PipelineKind::Matte,
            &uniform,
            [Some(content), Some(matte), None],
            output,
        ))
    }

    fn apply_effects(
        &mut self,
        mut current: usize,
        effects: &[LayerEffect],
    ) -> RenderResult<usize> {
        let region = self.arena.textures[current].region;
        for effect in effects {
            match *effect {
                LayerEffect::Blur { radius } => {
                    let box_radius = box_radius_gpu(radius);
                    if box_radius == 0 {
                        continue;
                    }
                    let uniform = ShaderUniform::zeroed();
                    current = self.run_same_region_pass(
                        "blur premultiply",
                        PipelineKind::Premultiply,
                        &uniform,
                        current,
                        None,
                        None,
                    );
                    let mut blur_uniform = ShaderUniform::zeroed();
                    blur_uniform.flags_u4[0] = box_radius;
                    for _ in 0..3 {
                        current = self.run_same_region_pass(
                            "blur horizontal",
                            PipelineKind::BlurH,
                            &blur_uniform,
                            current,
                            None,
                            None,
                        );
                        current = self.run_same_region_pass(
                            "blur vertical",
                            PipelineKind::BlurV,
                            &blur_uniform,
                            current,
                            None,
                            None,
                        );
                    }
                    let uniform = ShaderUniform::zeroed();
                    current = self.run_same_region_pass(
                        "blur unpremultiply",
                        PipelineKind::Unpremultiply,
                        &uniform,
                        current,
                        None,
                        None,
                    );
                }
                LayerEffect::ColorAdjust {
                    brightness,
                    contrast,
                    saturation,
                } => {
                    let mut uniform = ShaderUniform::zeroed();
                    uniform.flags_f = [
                        sanitize_unit_or_neutral(brightness),
                        sanitize_unit_or_neutral(contrast),
                        sanitize_unit_or_neutral(saturation),
                        0.0,
                    ];
                    current = self.run_same_region_pass(
                        "color adjust",
                        PipelineKind::ColorAdjust,
                        &uniform,
                        current,
                        None,
                        None,
                    );
                }
                LayerEffect::Glow {
                    color,
                    radius,
                    intensity,
                } => {
                    let mask = self.blur_alpha_chain(current, radius)?;
                    let color = sanitize_color(color);
                    let mut uniform = ShaderUniform::zeroed();
                    uniform.color = [
                        color.r.clamp(0.0, 1.0),
                        color.g.clamp(0.0, 1.0),
                        color.b.clamp(0.0, 1.0),
                        color.a.clamp(0.0, 1.0),
                    ];
                    uniform.flags_f[0] = if intensity.is_finite() {
                        intensity.max(0.0)
                    } else {
                        0.0
                    };
                    current = self.run_same_region_pass(
                        "glow",
                        PipelineKind::Glow,
                        &uniform,
                        current,
                        Some(mask),
                        None,
                    );
                }
                LayerEffect::Shadow {
                    color,
                    offset,
                    blur,
                } => {
                    let mask = self.blur_alpha_chain(current, blur)?;
                    let color = sanitize_color(color);
                    let mut uniform = ShaderUniform::zeroed();
                    uniform.color = [
                        color.r.clamp(0.0, 1.0),
                        color.g.clamp(0.0, 1.0),
                        color.b.clamp(0.0, 1.0),
                        color.a.clamp(0.0, 1.0),
                    ];
                    uniform.region = region_to_array(region);
                    uniform.target_info = [
                        self.target_width as f32,
                        self.target_height as f32,
                        quantize_shadow_offset(offset.x) as f32,
                        quantize_shadow_offset(offset.y) as f32,
                    ];
                    current = self.run_same_region_pass(
                        "shadow",
                        PipelineKind::Shadow,
                        &uniform,
                        current,
                        Some(mask),
                        None,
                    );
                }
            }
        }
        Ok(current)
    }

    fn apply_plugin_effects(
        &mut self,
        mut current: usize,
        effects: &[LayerPluginEffect],
        node: &NodeId,
        frame_index: u64,
        plugins: Option<&dyn PluginEffectHost>,
    ) -> RenderResult<usize> {
        if effects.is_empty() {
            return Ok(current);
        }
        let Some(host) = plugins else {
            return Err(RenderError::invalid(format!(
                "node `{node}` has plugin effects but no plugin host was provided"
            )));
        };
        for (effect_index, effect) in effects.iter().enumerate() {
            let region = self.arena.textures[current].region;
            let pixels = self.read_intermediate_pixels(current)?;
            let frame = crate::linear_straight_pixels_to_plugin_frame(
                &pixels,
                region.width,
                region.height,
            )?;
            let context = PluginEffectContext {
                node: node.clone(),
                effect_index,
                frame_index,
            };
            let output = host.apply(effect, &context, &frame)?;
            if output.width() != frame.width() || output.height() != frame.height() {
                return Err(RenderError::invalid(format!(
                    "plugin effect `{}` on node `{node}` (index {effect_index}) returned {}x{}, expected {}x{}",
                    effect.plugin,
                    output.width(),
                    output.height(),
                    frame.width(),
                    frame.height()
                )));
            }
            let pixels = crate::plugin_frame_to_linear_straight_pixels(&output);
            current = self.upload_intermediate_pixels("plugin effect output", region, &pixels)?;
        }
        Ok(current)
    }

    fn read_intermediate_pixels(&mut self, texture_index: usize) -> RenderResult<Vec<[f32; 4]>> {
        let region = self.arena.textures[texture_index].region;
        if region.is_empty() {
            return Err(RenderError::invalid(
                "plugin effect scratch region must not be empty",
            ));
        }
        let row_bytes = region
            .width
            .checked_mul(8)
            .ok_or_else(|| RenderError::gpu("plugin effect scratch region is too large"))?;
        let padded_bytes_per_row = align_to(row_bytes, 256);
        let buffer_size = u64::from(padded_bytes_per_row)
            .checked_mul(u64::from(region.height))
            .ok_or_else(|| RenderError::gpu("plugin effect scratch readback is too large"))?;
        let readback = self.renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ninocut plugin readback buffer"),
            size: buffer_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let texture = &self.arena.textures[texture_index].texture;
        self.encoder.copy_texture_to_buffer(
            wgpu::ImageCopyTexture {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::ImageCopyBuffer {
                buffer: &readback,
                layout: wgpu::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(region.height),
                },
            },
            wgpu::Extent3d {
                width: region.width,
                height: region.height,
                depth_or_array_layers: 1,
            },
        );
        let next_encoder = self.renderer.device.create_command_encoder(
            &wgpu::CommandEncoderDescriptor {
                label: Some("ninocut render encoder"),
            },
        );
        let encoder = std::mem::replace(&mut self.encoder, next_encoder);
        self.renderer.queue.submit([encoder.finish()]);

        let slice = readback.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        self.renderer.device.poll(wgpu::Maintain::Wait);
        receiver
            .recv()
            .map_err(|error| {
                RenderError::gpu(format!("plugin readback channel failed: {error}"))
            })?
            .map_err(|error| RenderError::gpu(format!("plugin readback mapping failed: {error}")))?;

        let data = slice.get_mapped_range();
        let mut pixels =
            Vec::with_capacity(region.width as usize * region.height as usize);
        let padded_row = padded_bytes_per_row as usize;
        for row in 0..region.height as usize {
            let row_start = row * padded_row;
            for column in 0..region.width as usize {
                let offset = row_start + column * 8;
                let channels = [
                    u16::from_le_bytes([data[offset], data[offset + 1]]),
                    u16::from_le_bytes([data[offset + 2], data[offset + 3]]),
                    u16::from_le_bytes([data[offset + 4], data[offset + 5]]),
                    u16::from_le_bytes([data[offset + 6], data[offset + 7]]),
                ];
                pixels.push([
                    f16_bits_to_f32(channels[0]),
                    f16_bits_to_f32(channels[1]),
                    f16_bits_to_f32(channels[2]),
                    f16_bits_to_f32(channels[3]),
                ]);
            }
        }
        drop(data);
        readback.unmap();
        Ok(pixels)
    }

    fn upload_intermediate_pixels(
        &mut self,
        label: &str,
        region: PixelRect,
        pixels: &[[f32; 4]],
    ) -> RenderResult<usize> {
        if region.is_empty() {
            return Err(RenderError::invalid(
                "plugin effect scratch region must not be empty",
            ));
        }
        let width = region.width as usize;
        let height = region.height as usize;
        let expected = width
            .checked_mul(height)
            .ok_or_else(|| RenderError::gpu("plugin effect scratch region is too large"))?;
        if pixels.len() != expected {
            return Err(RenderError::invalid(format!(
                "plugin effect output expected {expected} texels, got {}",
                pixels.len()
            )));
        }
        let row_bytes = region
            .width
            .checked_mul(8)
            .ok_or_else(|| RenderError::gpu("plugin effect scratch region is too large"))?;
        let padded_bytes_per_row = align_to(row_bytes, 256) as usize;
        let mut bytes = vec![0u8; padded_bytes_per_row * height];
        for (row_index, row) in pixels.chunks_exact(width).enumerate() {
            let destination =
                &mut bytes[row_index * padded_bytes_per_row..(row_index + 1) * padded_bytes_per_row];
            for (column, texel) in row.iter().enumerate() {
                let base = column * 8;
                for (channel, value) in texel.iter().enumerate() {
                    let encoded = f32_to_f16_bits(*value).to_le_bytes();
                    let offset = base + channel * 2;
                    destination[offset..offset + 2].copy_from_slice(&encoded);
                }
            }
        }
        let output = self
            .renderer
            .create_render_texture(label, INTERMEDIATE_FORMAT, region);
        self.renderer.queue.write_texture(
            wgpu::ImageCopyTexture {
                texture: &output.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(padded_bytes_per_row as u32),
                rows_per_image: Some(region.height),
            },
            wgpu::Extent3d {
                width: region.width,
                height: region.height,
                depth_or_array_layers: 1,
            },
        );
        let index = self.arena.textures.len();
        self.arena.textures.push(output);
        Ok(index)
    }

    fn blur_alpha_chain(&mut self, content: usize, radius: f32) -> RenderResult<usize> {
        let uniform = ShaderUniform::zeroed();
        let mut current = self.run_same_region_pass(
            "alpha extract",
            PipelineKind::ExtractAlpha,
            &uniform,
            content,
            None,
            None,
        );
        let box_radius = box_radius_gpu(radius);
        if box_radius == 0 {
            return Ok(current);
        }
        let mut blur_uniform = ShaderUniform::zeroed();
        blur_uniform.flags_u4[0] = box_radius;
        for _ in 0..3 {
            current = self.run_same_region_pass(
                "alpha blur horizontal",
                PipelineKind::BlurH,
                &blur_uniform,
                current,
                None,
                None,
            );
            current = self.run_same_region_pass(
                "alpha blur vertical",
                PipelineKind::BlurV,
                &blur_uniform,
                current,
                None,
                None,
            );
        }
        Ok(current)
    }

    fn composite_offscreen(
        &mut self,
        canvas: usize,
        source: usize,
        layer: &Layer,
        opacity: f32,
        bounded_support: Option<PixelRect>,
    ) -> RenderResult<usize> {
        let canvas_region = self.arena.textures[canvas].region;
        let source_region = self.arena.textures[source].region;
        let mut uniform = ShaderUniform::zeroed();
        uniform.source_region = region_to_array(source_region);
        uniform.target_region = region_to_array(canvas_region);
        uniform.params[0] = opacity;
        uniform.flags_u2[0] = blend_mode_id(layer.blend);
        if let Some(clip) = layer.clip {
            uniform.clip = [clip.x, clip.y, clip.width, clip.height];
            uniform.flags_u2[1] = 1;
        }
        if let Some(support) = bounded_support {
            uniform.support = region_to_array(support);
            // Native blur/shadow scratch regions extend one column/row past
            // the bounded support and replicate that tail to the target edge;
            // plugin-only scratch regions are exactly the support rectangle
            // and must not smear their edge pixels beyond it.
            let has_tail = source_region.right() > support.right()
                || source_region.bottom() > support.bottom();
            uniform.flags_u4[0] = u32::from(has_tail);
        }
        let output =
            self.renderer
                .create_render_texture("composite", INTERMEDIATE_FORMAT, canvas_region);
        let index = self.run_pass(
            "composite",
            PipelineKind::Composite,
            &uniform,
            [Some(canvas), Some(source), None],
            output,
        );
        Ok(index)
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_paint_uniform_base(
    uniform: &mut ShaderUniform,
    region: PixelRect,
    bounds: Rect,
    inverse: Affine,
    layer: &Layer,
    opacity: f32,
    radius: f32,
    stroke_width: f32,
    color: Color,
    shape_kind: u32,
    paint_kind: u32,
) {
    uniform.region = region_to_array(region);
    uniform.bounds = [bounds.x, bounds.y, bounds.width, bounds.height];
    uniform.color = [color.r, color.g, color.b, color.a];
    uniform.inv_m = [inverse.m11, inverse.m12, inverse.m21, inverse.m22];
    uniform.inv_t = [inverse.tx, inverse.ty, 0.0, 0.0];
    if let Some(clip) = layer.clip {
        uniform.clip = [clip.x, clip.y, clip.width, clip.height];
        uniform.flags_u2[1] = 1;
    }
    uniform.params = [radius, stroke_width, opacity, 0.0];
    uniform.flags_u[0] = shape_kind;
    uniform.flags_u[1] = paint_kind;
    uniform.flags_u2[0] = blend_mode_id(layer.blend);
}

fn apply_gradient_uniform(uniform: &mut ShaderUniform, geometry: GradientGeometry) {
    match geometry {
        GradientGeometry::Linear { angle_deg } => {
            uniform.flags_u[2] = 0;
            uniform.flags_u[3] = 0;
            uniform.params[3] = angle_deg;
            uniform.gradient = [0.0, 0.0, 0.0, 0.0];
            uniform.flags_u4[0] = u32::from(angle_deg.is_finite());
        }
        GradientGeometry::Radial { shape, center } => {
            uniform.flags_u[2] = 1;
            uniform.flags_u[3] = match shape {
                RadialShape::Circle => 0,
                RadialShape::Ellipse => 1,
            };
            uniform.gradient = [center.x, center.y, 0.0, 0.0];
            uniform.flags_u4[0] =
                u32::from(center.x.is_finite() && center.y.is_finite());
        }
    }
}

fn region_to_array(region: PixelRect) -> [f32; 4] {
    [
        region.x as f32,
        region.y as f32,
        region.width as f32,
        region.height as f32,
    ]
}

fn frame_to_linear_texels(frame: &Frame) -> Vec<[f32; 4]> {
    let mut data = Vec::with_capacity((frame.width() * frame.height()) as usize);
    for chunk in frame.pixels().chunks_exact(4) {
        let color = Color::from_srgba8(chunk[0], chunk[1], chunk[2], chunk[3]);
        data.push(color.to_array());
    }
    data
}

fn build_path_segments(shape: &PathShape, stroke: Option<f32>) -> Vec<[f32; 4]> {
    let mut segments = Vec::new();
    match stroke {
        None => {
            for contour in &shape.contours {
                let points = &contour.points;
                if points.len() < 3 {
                    continue;
                }
                let count = points.len();
                for index in 0..count {
                    let a = points[index];
                    let b = points[(index + 1) % count];
                    segments.push([a.x, a.y, b.x, b.y]);
                }
            }
        }
        Some(_) => {
            for contour in &shape.contours {
                let points = &contour.points;
                let count = points.len();
                if count < 2 {
                    continue;
                }
                let edge_count = if contour.closed { count } else { count - 1 };
                for index in 0..edge_count {
                    let a = points[index];
                    let b = points[(index + 1) % count];
                    segments.push([a.x, a.y, b.x, b.y]);
                }
            }
        }
    }
    segments
}

fn blend_mode_id(blend: BlendMode) -> u32 {
    match blend {
        BlendMode::Normal => BLEND_NORMAL,
        BlendMode::Multiply => BLEND_MULTIPLY,
        BlendMode::Screen => BLEND_SCREEN,
        BlendMode::Add => BLEND_ADD,
        BlendMode::Overlay => BLEND_OVERLAY,
    }
}

fn box_radius_gpu(radius: f32) -> u32 {
    if radius.is_nan() {
        return 0;
    }
    let radius = radius.clamp(0.0, MAX_BLUR_RADIUS);
    if radius <= 0.0 {
        return 0;
    }
    let sigma = radius * 0.5;
    let quantized = (((1.0 + 4.0 * sigma * sigma).sqrt() - 1.0) * 0.5).round();
    if quantized < 1.0 {
        1
    } else {
        (quantized as u32).min(MAX_BOX_RADIUS)
    }
}

fn sanitize_color(color: Color) -> Color {
    if color.r.is_finite()
        && color.g.is_finite()
        && color.b.is_finite()
        && color.a.is_finite()
    {
        color
    } else {
        Color::TRANSPARENT
    }
}

fn sanitize_gradient_color(color: Color) -> Color {
    if color.r.is_finite()
        && color.g.is_finite()
        && color.b.is_finite()
        && color.a.is_finite()
    {
        Color::new(
            color.r.clamp(0.0, 1.0),
            color.g.clamp(0.0, 1.0),
            color.b.clamp(0.0, 1.0),
            color.a.clamp(0.0, 1.0),
        )
    } else {
        Color::TRANSPARENT
    }
}

fn sanitize_unit_or_neutral(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        1.0
    }
}

fn sanitize_radius(radius: f32) -> f32 {
    if radius.is_finite() {
        radius.max(0.0)
    } else {
        0.0
    }
}

fn rect_is_finite(rect: Rect) -> bool {
    rect.x.is_finite() && rect.y.is_finite() && rect.width.is_finite() && rect.height.is_finite()
}

fn affine_is_finite(affine: Affine) -> bool {
    affine.m11.is_finite()
        && affine.m12.is_finite()
        && affine.m21.is_finite()
        && affine.m22.is_finite()
        && affine.tx.is_finite()
        && affine.ty.is_finite()
}

#[derive(Debug, Clone, Copy)]
struct Placement {
    affine: Affine,
    inverse: Affine,
}

impl Placement {
    fn new(bounds: Rect, transform: ninocut_core::Transform, affine: Option<Affine>) -> Option<Self> {
        let affine = affine.unwrap_or_else(|| Affine::from_transform(bounds, transform));
        if !affine_is_finite(affine) {
            return None;
        }
        let inverse = affine.inverse()?;
        if !affine_is_finite(inverse) {
            return None;
        }
        Some(Self { affine, inverse })
    }

    fn aabb(&self, bounds: Rect) -> Rect {
        self.affine.transform_rect(bounds)
    }
}

#[derive(Debug, Clone, Copy)]
enum LayerBounds {
    Empty,
    Bounded(PixelRect),
    FullTarget,
}

fn layer_pre_clip_bounds(
    layer: &Layer,
    depth: usize,
    target_w: u32,
    target_h: u32,
) -> LayerBounds {
    if !layer.visible
        || depth > MAX_GPU_GROUP_DEPTH
        || !layer.opacity.is_finite()
        || layer.opacity <= 0.0
    {
        return LayerBounds::Empty;
    }
    let mut bounds = match &layer.content {
        LayerContent::Group(children) => {
            if children.iter().any(subtree_has_effects) {
                return LayerBounds::FullTarget;
            }
            let mut union: Option<PixelRect> = None;
            for child in children {
                match layer_bounds(child, depth + 1, target_w, target_h) {
                    LayerBounds::Empty => {}
                    LayerBounds::FullTarget => return LayerBounds::FullTarget,
                    LayerBounds::Bounded(rect) => union = union_pixel_rect(union, rect),
                }
            }
            match union {
                Some(rect) => LayerBounds::Bounded(rect),
                None => LayerBounds::Empty,
            }
        }
        _ => raw_content_bounds(layer, target_w, target_h),
    };
    if let LayerBounds::Bounded(rect) = bounds {
        if !layer.effects.is_empty() || !layer.plugin_effects.is_empty() {
            let expanded = effect_region_bounds(rect, &layer.effects, target_w, target_h);
            bounds = LayerBounds::Bounded(plugin_effect_region_bounds(
                expanded,
                &layer.plugin_effects,
                target_w,
                target_h,
            ));
        }
    }
    bounds
}

fn layer_bounds(layer: &Layer, depth: usize, target_w: u32, target_h: u32) -> LayerBounds {
    let mut bounds = layer_pre_clip_bounds(layer, depth, target_w, target_h);
    if let Some(clip) = layer.clip {
        if !rect_is_finite(clip) {
            return LayerBounds::Empty;
        }
        let clip_bounds = pixel_bounds_in_target(clip, target_w, target_h);
        bounds = match (bounds, clip_bounds) {
            (LayerBounds::Empty, _) | (_, None) => LayerBounds::Empty,
            (LayerBounds::FullTarget, Some(rect)) => LayerBounds::Bounded(rect),
            (LayerBounds::Bounded(rect), Some(clip_rect)) => {
                match intersect_pixel_rect(rect, clip_rect) {
                    Some(intersected) => LayerBounds::Bounded(intersected),
                    None => LayerBounds::Empty,
                }
            }
        };
    }
    bounds
}

fn subtree_has_effects(layer: &Layer) -> bool {
    !layer.effects.is_empty()
        || !layer.plugin_effects.is_empty()
        || matches!(&layer.content, LayerContent::Group(children) if children.iter().any(subtree_has_effects))
}

fn raw_content_bounds(layer: &Layer, target_w: u32, target_h: u32) -> LayerBounds {
    let target = PixelRect::full(target_w, target_h);
    match &layer.content {
        LayerContent::PathFill { .. } => {
            return path_content_bounds(layer, None, target);
        }
        LayerContent::PathStroke { width, .. } => {
            return path_content_bounds(layer, Some(*width), target);
        }
        LayerContent::Group(_) => return LayerBounds::FullTarget,
        _ => {}
    }
    let Some(bounds) = content_local_bounds(layer) else {
        return LayerBounds::Empty;
    };
    if !rect_is_finite(bounds) || bounds.width <= 0.0 || bounds.height <= 0.0 {
        return LayerBounds::Empty;
    }
    let Some(placement) = Placement::new(bounds, layer.transform, layer.affine) else {
        return LayerBounds::Empty;
    };
    match &layer.content {
        LayerContent::Stroke { width, .. } | LayerContent::GradientStroke { width, .. } => {
            if !width.is_finite() || *width <= 0.0 {
                return LayerBounds::Empty;
            }
        }
        LayerContent::Solid(_)
        | LayerContent::RoundedRect { .. }
        | LayerContent::Ellipse { .. }
        | LayerContent::Image { .. }
        | LayerContent::Gradient(_) => {}
        LayerContent::PathFill { .. }
        | LayerContent::PathStroke { .. }
        | LayerContent::Group(_) => return LayerBounds::FullTarget,
    }
    let target_aabb = placement.aabb(expand_local_bounds(bounds, COVERAGE_AA_REACH));
    match coverage_pixel_bounds_in_target(target_aabb, target_w, target_h) {
        Some(rect) => LayerBounds::Bounded(rect),
        None => LayerBounds::Empty,
    }
}

/// Local-space bounds that can receive painted content. Image layers clipped
/// to a rounded or plain rectangle use the intersection of the fitted image
/// bounds and the clip bounds so bounded effects and scratch regions match the
/// visible content.
fn content_local_bounds(layer: &Layer) -> Option<Rect> {
    match &layer.content {
        LayerContent::Image {
            clip: Some(clip), ..
        } => intersect_local_rect(layer.bounds, clip.bounds),
        _ => Some(layer.bounds),
    }
}

fn intersect_local_rect(a: Rect, b: Rect) -> Option<Rect> {
    if !rect_is_finite(a) || !rect_is_finite(b) {
        return None;
    }
    let left = a.left().max(b.left());
    let right = a.right().min(b.right());
    let top = a.top().max(b.top());
    let bottom = a.bottom().min(b.bottom());
    if left < right && top < bottom {
        Some(Rect::new(left, top, right - left, bottom - top))
    } else {
        None
    }
}

fn path_content_bounds(
    layer: &Layer,
    stroke: Option<f32>,
    target: PixelRect,
) -> LayerBounds {
    let bounds = layer.bounds;
    if !rect_is_finite(bounds) {
        return LayerBounds::Empty;
    }
    let stroke_half = match stroke {
        Some(width) => {
            if !width.is_finite() || width <= 0.0 {
                return LayerBounds::Empty;
            }
            width * 0.5
        }
        None => 0.0,
    };
    let Some(placement) = Placement::new(bounds, layer.transform, layer.affine) else {
        return LayerBounds::Empty;
    };
    let local_aabb = expand_local_bounds(bounds, stroke_half + COVERAGE_AA_REACH);
    let target_aabb = placement.aabb(local_aabb);
    match coverage_pixel_bounds(target_aabb, target) {
        Some((start_x, start_y, end_x, end_y)) => LayerBounds::Bounded(PixelRect::new(
            start_x,
            start_y,
            end_x - start_x,
            end_y - start_y,
        )),
        None => LayerBounds::Empty,
    }
}

fn expand_local_bounds(bounds: Rect, reach: f32) -> Rect {
    Rect::new(
        bounds.x - reach,
        bounds.y - reach,
        bounds.width + reach * 2.0,
        bounds.height + reach * 2.0,
    )
}

/// Pixel range whose centers can fall strictly inside the analytic coverage
/// support. Unlike pixel_bounds, boundary pixels with centers exactly on the
/// support edge are excluded (their coverage is zero), so integer-aligned
/// shapes do not grow an artificial transparent border for bounded effects or
/// plugin frames.
fn coverage_pixel_bounds(bounds: Rect, region: PixelRect) -> Option<(u32, u32, u32, u32)> {
    if !rect_is_finite(bounds) {
        return None;
    }
    let region_left = region.x as f32;
    let region_top = region.y as f32;
    let region_right = region.right() as f32;
    let region_bottom = region.bottom() as f32;
    let start_x = ((bounds.left() - 0.5).floor() + 1.0).clamp(region_left, region_right) as u32;
    let start_y = ((bounds.top() - 0.5).floor() + 1.0).clamp(region_top, region_bottom) as u32;
    let end_x = (bounds.right() - 0.5).ceil().clamp(region_left, region_right) as u32;
    let end_y = (bounds.bottom() - 0.5).ceil().clamp(region_top, region_bottom) as u32;
    if start_x >= end_x || start_y >= end_y {
        return None;
    }
    Some((start_x, start_y, end_x, end_y))
}

fn coverage_pixel_bounds_in_target(
    rect: Rect,
    target_w: u32,
    target_h: u32,
) -> Option<PixelRect> {
    let target = PixelRect::full(target_w, target_h);
    coverage_pixel_bounds(rect, target).map(|(start_x, start_y, end_x, end_y)| {
        PixelRect::new(start_x, start_y, end_x - start_x, end_y - start_y)
    })
}

fn pixel_bounds(bounds: Rect, region: PixelRect) -> Option<(u32, u32, u32, u32)> {
    if !rect_is_finite(bounds) {
        return None;
    }
    let region_left = region.x as f32;
    let region_top = region.y as f32;
    let region_right = region.right() as f32;
    let region_bottom = region.bottom() as f32;
    let start_x = bounds.left().floor().clamp(region_left, region_right) as u32;
    let start_y = bounds.top().floor().clamp(region_top, region_bottom) as u32;
    let end_x = bounds.right().ceil().clamp(region_left, region_right) as u32;
    let end_y = bounds.bottom().ceil().clamp(region_top, region_bottom) as u32;
    if start_x >= end_x || start_y >= end_y {
        return None;
    }
    Some((start_x, start_y, end_x, end_y))
}

fn pixel_bounds_in_target(rect: Rect, target_w: u32, target_h: u32) -> Option<PixelRect> {
    let target = PixelRect::full(target_w, target_h);
    pixel_bounds(rect, target).map(|(start_x, start_y, end_x, end_y)| {
        PixelRect::new(start_x, start_y, end_x - start_x, end_y - start_y)
    })
}

fn union_pixel_rect(a: Option<PixelRect>, b: PixelRect) -> Option<PixelRect> {
    match a {
        None => Some(b),
        Some(a) => {
            let left = a.x.min(b.x);
            let top = a.y.min(b.y);
            let right = a.right().max(b.right());
            let bottom = a.bottom().max(b.bottom());
            Some(PixelRect::new(left, top, right - left, bottom - top))
        }
    }
}

fn intersect_pixel_rect(a: PixelRect, b: PixelRect) -> Option<PixelRect> {
    let left = a.x.max(b.x);
    let top = a.y.max(b.y);
    let right = a.right().min(b.right());
    let bottom = a.bottom().min(b.bottom());
    if left < right && top < bottom {
        Some(PixelRect::new(left, top, right - left, bottom - top))
    } else {
        None
    }
}

fn expand_pixel_rect(rect: PixelRect, reach: u32, target_w: u32, target_h: u32) -> PixelRect {
    let left = rect.x.saturating_sub(reach);
    let top = rect.y.saturating_sub(reach);
    let right = rect.right().saturating_add(reach).min(target_w);
    let bottom = rect.bottom().saturating_add(reach).min(target_h);
    PixelRect::new(left, top, right - left, bottom - top)
}

fn extend_effect_scratch_region(rect: PixelRect, target_w: u32, target_h: u32) -> PixelRect {
    let right = rect.right().saturating_add(1).min(target_w);
    let bottom = rect.bottom().saturating_add(1).min(target_h);
    PixelRect::new(rect.x, rect.y, right - rect.x, bottom - rect.y)
}

fn shift_pixel_rect(
    rect: PixelRect,
    dx: i64,
    dy: i64,
    target_w: u32,
    target_h: u32,
) -> Option<PixelRect> {
    let width = i64::from(target_w);
    let height = i64::from(target_h);
    let left = (i64::from(rect.x) + dx).clamp(0, width);
    let right = (i64::from(rect.right()) + dx).clamp(0, width);
    let top = (i64::from(rect.y) + dy).clamp(0, height);
    let bottom = (i64::from(rect.bottom()) + dy).clamp(0, height);
    if left < right && top < bottom {
        Some(PixelRect::new(
            left as u32,
            top as u32,
            (right - left) as u32,
            (bottom - top) as u32,
        ))
    } else {
        None
    }
}

fn effect_region_bounds(
    mut bounds: PixelRect,
    effects: &[LayerEffect],
    target_w: u32,
    target_h: u32,
) -> PixelRect {
    for effect in effects {
        match *effect {
            LayerEffect::Blur { radius } => {
                bounds = expand_pixel_rect(bounds, blur_reach_pixels(radius), target_w, target_h);
            }
            LayerEffect::Glow { radius, .. } => {
                bounds = expand_pixel_rect(bounds, blur_reach_pixels(radius), target_w, target_h);
            }
            LayerEffect::ColorAdjust { .. } => {}
            LayerEffect::Shadow { offset, blur, .. } => {
                let expanded =
                    expand_pixel_rect(bounds, blur_reach_pixels(blur), target_w, target_h);
                let shifted = shift_pixel_rect(
                    expanded,
                    i64::from(quantize_shadow_offset(offset.x)),
                    i64::from(quantize_shadow_offset(offset.y)),
                    target_w,
                    target_h,
                );
                bounds = match shifted {
                    Some(shifted) => union_pixel_rect(Some(expanded), shifted).unwrap_or(expanded),
                    None => expanded,
                };
            }
        }
    }
    bounds
}

fn plugin_effect_region_bounds(
    mut bounds: PixelRect,
    plugin_effects: &[LayerPluginEffect],
    target_w: u32,
    target_h: u32,
) -> PixelRect {
    for effect in plugin_effects {
        bounds = expand_pixel_rect(
            bounds,
            plugin_effect_padding_pixels(effect.padding),
            target_w,
            target_h,
        );
    }
    bounds
}

fn align_to(value: u32, alignment: u32) -> u32 {
    value.div_ceil(alignment) * alignment
}

/// Decode an IEEE 754 binary16 value (as read back from `RGBA16F` working
/// textures) into f32 without depending on platform float helpers.
fn f16_bits_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exponent = u32::from((bits >> 10) & 0x1f);
    let mantissa = u32::from(bits & 0x03ff);
    let value = if exponent == 0 {
        if mantissa == 0 {
            sign
        } else {
            let mut mantissa = mantissa;
            let mut exponent = -14i32;
            while mantissa & 0x0400 == 0 {
                mantissa <<= 1;
                exponent -= 1;
            }
            let mantissa = mantissa & 0x03ff;
            let exponent = (exponent + 127) as u32;
            sign | (exponent << 23) | (mantissa << 13)
        }
    } else if exponent == 31 {
        sign | 0x7f80_0000 | (mantissa << 13)
    } else {
        let exponent = exponent + 112;
        sign | (exponent << 23) | (mantissa << 13)
    };
    f32::from_bits(value)
}

/// Encode an f32 value into IEEE 754 binary16 with round-to-nearest-even for
/// uploading linear straight-alpha texels back into `RGBA16F` textures.
fn f32_to_f16_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32;
    let mantissa = bits & 0x007f_ffff;
    if exponent == 0xff {
        if mantissa == 0 {
            return sign | 0x7c00;
        }
        let payload = ((mantissa >> 13) as u16) | 0x0200;
        return sign | 0x7c00 | payload;
    }
    let unbiased = exponent - 127;
    if unbiased > 15 {
        return sign | 0x7c00;
    }
    if unbiased >= -14 {
        let mut half_exponent = (unbiased + 15) as u32;
        let mut half_mantissa = mantissa >> 13;
        let round = (mantissa >> 12) & 1;
        let sticky = (mantissa & 0x0fff) != 0;
        if round == 1 && (sticky || (half_mantissa & 1) == 1) {
            half_mantissa += 1;
            if half_mantissa == 0x0400 {
                half_mantissa = 0;
                half_exponent += 1;
                if half_exponent >= 31 {
                    return sign | 0x7c00;
                }
            }
        }
        return sign | ((half_exponent as u16) << 10) | (half_mantissa as u16);
    }
    if unbiased < -25 {
        return sign;
    }
    let shift = (-unbiased - 1) as u32;
    let significand = 0x0080_0000 | mantissa;
    let mut half_mantissa = significand >> shift;
    let remainder = significand & ((1u32 << shift) - 1);
    let halfway = 1u32 << (shift - 1);
    if remainder > halfway || (remainder == halfway && (half_mantissa & 1) == 1) {
        half_mantissa += 1;
    }
    sign | (half_mantissa as u16)
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use ninocut_core::{BlendMode, Color, NodeId, Rect};

    use super::{align_to, box_radius_gpu, f16_bits_to_f32, f32_to_f16_bits, ShaderUniform};
    use crate::display::{DisplayList, Layer, LayerEffect, LayerPluginEffect};
    use crate::{
        GpuRenderer, PluginEffectContext, PluginEffectHost, RenderError, RenderResult,
        MAX_BLUR_RADIUS,
    };

    fn gpu_renderer_for_test() -> Option<GpuRenderer> {
        match GpuRenderer::new() {
            Ok(renderer) => Some(renderer),
            Err(error) => {
                if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
                    panic!("NINOCUT_REQUIRE_GPU=1 requires a GPU adapter: {error}");
                }
                eprintln!("GPU unavailable, skipping GPU test: {error}");
                None
            }
        }
    }

    fn gpu_facade_for_test() -> Option<crate::Renderer> {
        match crate::Renderer::new(crate::Backend::Gpu) {
            Ok(renderer) => Some(renderer),
            Err(error) => {
                if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
                    panic!("NINOCUT_REQUIRE_GPU=1 requires a GPU adapter: {error}");
                }
                eprintln!("GPU unavailable, skipping GPU test: {error}");
                None
            }
        }
    }

    #[test]
    fn uniform_matches_the_wgsl_layout() {
        assert_eq!(std::mem::size_of::<ShaderUniform>(), 304);
        assert_eq!(box_radius_gpu(0.0), 0);
        assert_eq!(box_radius_gpu(f32::NAN), 0);
        assert_eq!(box_radius_gpu(1.0e30), 64);
        assert_eq!(
            crate::blur_reach_pixels(1.0e30),
            box_radius_gpu(MAX_BLUR_RADIUS) * 3
        );
    }

    #[test]
    fn half_float_conversion_round_trips_plugin_texels() {
        assert_eq!(f32_to_f16_bits(0.0), 0x0000);
        assert_eq!(f32_to_f16_bits(-0.0), 0x8000);
        assert_eq!(f32_to_f16_bits(0.5), 0x3800);
        assert_eq!(f32_to_f16_bits(1.0), 0x3c00);
        assert_eq!(f16_bits_to_f32(0x3c00), 1.0);
        assert_eq!(f16_bits_to_f32(0x3800), 0.5);
        assert_eq!(f16_bits_to_f32(0x0001), 5.960_464_5e-8);
        assert_eq!(f32_to_f16_bits(2.980_232_2e-8), 0x0000);
        assert_eq!(f32_to_f16_bits(4.470_348_4e-8), 0x0001);
        assert_eq!(f32_to_f16_bits(f32::INFINITY), 0x7c00);
        assert!(f16_bits_to_f32(0x7c00).is_infinite());
        assert!(f16_bits_to_f32(f32_to_f16_bits(f32::NAN)).is_nan());
        for value in [
            0.0f32,
            1.0,
            0.5,
            0.25,
            0.1,
            1.0 / 255.0,
            0.003,
            5.960_464_5e-8,
        ] {
            let round_trip = f16_bits_to_f32(f32_to_f16_bits(value));
            assert!(
                (round_trip - value).abs() <= value.abs() * 0.001 + 1.0e-7,
                "half round trip failed for {value}: got {round_trip}"
            );
        }
    }

    #[test]
    fn upload_rgba32f_handles_aligned_and_padded_rows() {
        let Some(renderer) = gpu_renderer_for_test() else {
            return;
        };
        for width in [16u32, 3u32] {
            let height = 2u32;
            let mut data = Vec::new();
            for y in 0..height {
                for x in 0..width {
                    data.push([
                        x as f32 + 0.25,
                        y as f32 + 0.5,
                        (x + y * width) as f32,
                        (x ^ y) as f32 + 0.75,
                    ]);
                }
            }
            let texture = renderer
                .upload_rgba32f("upload test", width, height, &data)
                .unwrap();
            let row_bytes = width * 16;
            let padded = align_to(row_bytes, 256);
            let buffer = renderer.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("upload test readback"),
                size: u64::from(padded) * u64::from(height),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = renderer.device.create_command_encoder(
                &wgpu::CommandEncoderDescriptor {
                    label: Some("upload test readback encoder"),
                },
            );
            encoder.copy_texture_to_buffer(
                wgpu::ImageCopyTexture {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::ImageCopyBuffer {
                    buffer: &buffer,
                    layout: wgpu::ImageDataLayout {
                        offset: 0,
                        bytes_per_row: Some(padded),
                        rows_per_image: Some(height),
                    },
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            renderer.queue.submit([encoder.finish()]);
            let slice = buffer.slice(..);
            let (sender, receiver) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
            renderer.device.poll(wgpu::Maintain::Wait);
            receiver.recv().unwrap().unwrap();
            let bytes = slice.get_mapped_range();
            for y in 0..height as usize {
                let row_start = y * padded as usize;
                for x in 0..width as usize {
                    let offset = row_start + x * 16;
                    let actual: [f32; 4] =
                        bytemuck::pod_read_unaligned(&bytes[offset..offset + 16]);
                    let expected = data[y * width as usize + x];
                    assert_eq!(
                        actual.map(f32::to_bits),
                        expected.map(f32::to_bits),
                        "width {width} texel ({x}, {y})"
                    );
                }
            }
            drop(bytes);
            buffer.unmap();
        }
    }

    #[test]
    fn gpu_renders_a_solid_rectangle_when_available() {
        let Some(renderer) = gpu_renderer_for_test() else {
            return;
        };
        eprintln!("GPU adapter: {}", renderer.adapter_name());

        let list = DisplayList::new(32, 32).with_layer(Layer::solid(
            NodeId::new("red").unwrap(),
            Rect::new(0.0, 0.0, 32.0, 32.0),
            Color::from_srgba8(255, 0, 0, 255),
        ));
        let frame = renderer.render(&list).unwrap();
        assert_eq!(frame.width(), 32);
        assert_eq!(frame.height(), 32);
        let pixel = frame.pixel(16, 16).unwrap();
        assert!(pixel[0] > 250, "red was {}", pixel[0]);
        assert!(pixel[1] < 5, "green was {}", pixel[1]);
        assert_eq!(pixel[3], 255);
    }

    #[test]
    fn gpu_respects_rectangle_bounds() {
        let Some(renderer) = gpu_renderer_for_test() else {
            return;
        };
        let list = DisplayList::new(32, 32).with_layer(Layer::solid(
            NodeId::new("quad").unwrap(),
            Rect::new(8.0, 8.0, 16.0, 16.0),
            Color::from_srgba8(0, 255, 0, 255),
        ));
        let frame = renderer.render(&list).unwrap();
        assert!(frame.pixel(16, 16).unwrap()[3] > 250);
        assert_eq!(frame.pixel(2, 2).unwrap()[3], 0);
    }

    #[test]
    fn gpu_applies_translations() {
        let Some(renderer) = gpu_renderer_for_test() else {
            return;
        };
        let transform = ninocut_core::Transform {
            position: ninocut_core::Vec3::new(8.0, 8.0, 0.0),
            ..ninocut_core::Transform::identity()
        };
        let list = DisplayList::new(32, 32).with_layer(
            Layer::solid(
                NodeId::new("translated").unwrap(),
                Rect::new(0.0, 0.0, 8.0, 8.0),
                Color::from_srgba8(255, 0, 0, 255),
            )
            .with_transform(transform),
        );
        let frame = renderer.render(&list).unwrap();
        assert!(frame.pixel(12, 12).unwrap()[3] > 250);
        assert_eq!(frame.pixel(2, 2).unwrap()[3], 0);
    }

    #[test]
    fn gpu_renders_image_layers() {
        let Some(renderer) = gpu_renderer_for_test() else {
            return;
        };
        let image = std::sync::Arc::new(
            Frame::filled(2, 2, Color::from_srgba8(0, 255, 0, 255)).unwrap(),
        );
        let list = DisplayList::new(32, 32).with_layer(Layer::image(
            NodeId::new("image").unwrap(),
            Rect::new(8.0, 8.0, 16.0, 16.0),
            image,
        ));
        let frame = renderer.render(&list).unwrap();
        let pixel = frame.pixel(16, 16).unwrap();
        assert!(pixel[1] > 250, "green was {}", pixel[1]);
        assert_eq!(frame.pixel(2, 2).unwrap()[3], 0);
    }

    #[test]
    fn gpu_renders_ellipses_and_inside_strokes() {
        let Some(renderer) = gpu_renderer_for_test() else {
            return;
        };
        let list = DisplayList::new(32, 32)
            .with_layer(Layer::ellipse(
                NodeId::new("ellipse").unwrap(),
                Rect::new(4.0, 4.0, 24.0, 24.0),
                Color::from_srgba8(255, 0, 0, 255),
            ))
            .with_layer(Layer::stroke(
                NodeId::new("ring").unwrap(),
                Rect::new(8.0, 8.0, 16.0, 16.0),
                Color::from_srgba8(0, 0, 255, 255),
                2.0,
                crate::StrokeShape::Ellipse,
            ));
        let frame = renderer.render(&list).unwrap();
        assert!(frame.pixel(16, 16).unwrap()[0] > 200, "ellipse fill missing");
        assert_eq!(frame.pixel(4, 4).unwrap()[3], 0);
        assert!(frame.pixel(9, 16).unwrap()[2] > 100);
    }

    use crate::{Backend, CpuRenderer, Frame, Renderer};

    fn assert_close(gpu: &Frame, cpu: &Frame, tolerance: u8) {
        assert_eq!(gpu.width(), cpu.width());
        assert_eq!(gpu.height(), cpu.height());
        let mut worst = 0u8;
        let mut first = None;
        for y in 0..gpu.height() {
            for x in 0..gpu.width() {
                let actual = gpu.pixel(x, y).unwrap();
                let expected = cpu.pixel(x, y).unwrap();
                for channel in 0..4 {
                    let difference = actual[channel].abs_diff(expected[channel]);
                    if difference > worst {
                        worst = difference;
                    }
                    if difference > tolerance && first.is_none() {
                        first = Some((x, y, actual, expected, channel));
                    }
                }
            }
        }
        assert!(
            first.is_none(),
            "GPU/CPU pixel difference {worst} exceeds tolerance {tolerance}: first {first:?}"
        );
    }

    #[test]
    fn gpu_reports_no_warning_for_supported_content() {
        let Some(renderer) = gpu_facade_for_test() else {
            return;
        };
        let group = Layer::group(
            NodeId::new("badge").unwrap(),
            vec![
                Layer::rounded(
                    NodeId::new("badge-fill").unwrap(),
                    Rect::new(4.0, 4.0, 16.0, 16.0),
                    Color::from_srgba8(20, 60, 200, 255),
                    4.0,
                ),
                Layer::stroke(
                    NodeId::new("badge-stroke").unwrap(),
                    Rect::new(4.0, 4.0, 16.0, 16.0),
                    Color::WHITE,
                    2.0,
                    crate::StrokeShape::RoundedRect { radius: 4.0 },
                ),
            ],
        );
        let list = DisplayList::new(24, 24).with_layer(group);
        let outcome = renderer.render_outcome(&list).unwrap();
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        assert_eq!(outcome.backend, Backend::Gpu);
        assert!(outcome.frame.pixel(12, 12).unwrap()[3] > 0);
    }

    fn gpu_outcome(list: &DisplayList) -> Option<crate::RenderOutcome> {
        let renderer = gpu_facade_for_test()?;
        Some(renderer.render_outcome(list).unwrap())
    }

    #[test]
    fn gpu_matches_cpu_for_gradients_paths_masks_blends_groups_and_clips() {
        use crate::display::{
            Affine, FillRule, Gradient, GradientGeometry, GradientShape, GradientStop, LayerMask,
            MaskCombine, MaskShape, Paint, PathContour, PathShape, RadialShape,
        };
        let stops = vec![
            GradientStop {
                color: Color::from_srgba8(255, 60, 20, 255),
                position: Some(0.0),
            },
            GradientStop {
                color: Color::from_srgba8(20, 80, 255, 180),
                position: Some(1.0),
            },
        ];
        let triangle = PathShape {
            contours: vec![PathContour {
                points: vec![
                    ninocut_core::Vec2::new(6.0, 6.0),
                    ninocut_core::Vec2::new(30.0, 10.0),
                    ninocut_core::Vec2::new(16.0, 28.0),
                ],
                closed: true,
            }],
            fill_rule: FillRule::NonZero,
        };
        let mut image = Frame::filled(3, 2, Color::from_srgba8(220, 80, 40, 255)).unwrap();
        image.set_pixel(1, 0, [30, 220, 100, 180]);
        image.set_pixel(2, 1, [40, 60, 240, 120]);
        let image = std::sync::Arc::new(image);
        let mask = LayerMask {
            shape: MaskShape::Rect {
                x: 0.0,
                y: 0.0,
                width: 18.0,
                height: 26.0,
                corner_radius: 4.0,
            },
            affine: Affine {
                tx: 4.0,
                ty: 3.0,
                ..Affine::IDENTITY
            },
            feather: 2.0,
            invert: false,
            opacity: 0.8,
            mode: MaskCombine::Add,
        };
        let polygon_mask = LayerMask {
            shape: MaskShape::Polygon {
                points: vec![
                    ninocut_core::Vec2::new(0.0, 0.0),
                    ninocut_core::Vec2::new(16.0, 0.0),
                    ninocut_core::Vec2::new(8.0, 16.0),
                ],
            },
            affine: Affine {
                tx: 8.0,
                ty: 6.0,
                ..Affine::IDENTITY
            },
            feather: 0.0,
            invert: false,
            opacity: 1.0,
            mode: MaskCombine::Intersect,
        };
        let list = DisplayList::new(48, 40)
            .with_background(Color::from_srgba8(25, 35, 55, 255))
            .with_layer(
                Layer::gradient(
                    NodeId::new("linear").unwrap(),
                    Rect::new(2.0, 2.0, 20.0, 14.0),
                    Gradient::new(GradientGeometry::Linear { angle_deg: 35.0 }, stops.clone())
                        .with_radius(4.0)
                        .with_shape(GradientShape::RoundedRect),
                )
                .with_opacity(0.85),
            )
            .with_layer(Layer::gradient(
                NodeId::new("radial").unwrap(),
                Rect::new(3.0, 20.0, 18.0, 14.0),
                Gradient::new(
                    GradientGeometry::Radial {
                        shape: RadialShape::Ellipse,
                        center: ninocut_core::Vec2::new(7.0, 5.0),
                    },
                    stops.clone(),
                )
                .with_shape(GradientShape::Ellipse),
            ))
            .with_layer(Layer::gradient_stroke(
                NodeId::new("gradient-stroke").unwrap(),
                Rect::new(24.0, 2.0, 18.0, 16.0),
                Gradient::new(GradientGeometry::Linear { angle_deg: 90.0 }, stops),
                3.0,
                crate::StrokeShape::RoundedRect { radius: 4.0 },
            ))
            .with_layer(
                Layer::solid(
                    NodeId::new("masked").unwrap(),
                    Rect::new(28.0, 18.0, 16.0, 16.0),
                    Color::from_srgba8(240, 230, 70, 230),
                )
                .with_masks(vec![mask, polygon_mask]),
            )
            .with_layer(
                Layer::path_fill(
                    NodeId::new("path-fill").unwrap(),
                    Rect::new(6.0, 6.0, 24.0, 22.0),
                    triangle.clone(),
                    Paint::Solid(Color::from_srgba8(70, 200, 240, 220)),
                )
                .with_transform(ninocut_core::Transform {
                    position: ninocut_core::Vec3::new(2.0, 4.0, 0.0),
                    rotation: ninocut_core::Vec3::new(0.0, 0.0, 15.0),
                    scale: ninocut_core::Vec3::new(0.9, 0.8, 1.0),
                    anchor: ninocut_core::Vec2::new(0.5, 0.5),
                }),
            )
            .with_layer(Layer::path_stroke(
                NodeId::new("path-stroke").unwrap(),
                Rect::new(12.0, 12.0, 24.0, 22.0),
                triangle,
                3.0,
                Paint::Gradient(Gradient::new(
                    GradientGeometry::Linear { angle_deg: 45.0 },
                    vec![
                        GradientStop {
                            color: Color::from_srgba8(250, 250, 250, 255),
                            position: Some(0.0),
                        },
                        GradientStop {
                            color: Color::from_srgba8(30, 30, 30, 255),
                            position: Some(1.0),
                        },
                    ],
                )),
            ))
            .with_layer(
                Layer::image(
                    NodeId::new("image").unwrap(),
                    Rect::new(36.0, 20.0, 10.0, 8.0),
                    image,
                )
                .with_transform(ninocut_core::Transform {
                    position: ninocut_core::Vec3::new(1.0, 2.0, 0.0),
                    rotation: ninocut_core::Vec3::new(0.0, 0.0, -12.0),
                    scale: ninocut_core::Vec3::new(1.2, 0.9, 1.0),
                    anchor: ninocut_core::Vec2::new(0.5, 0.5),
                })
                .with_opacity(0.9),
            )
            .with_layer(
                Layer::rounded(
                    NodeId::new("multiply").unwrap(),
                    Rect::new(30.0, 24.0, 12.0, 10.0),
                    Color::from_srgba8(180, 120, 200, 200),
                    2.0,
                )
                .with_blend(BlendMode::Multiply),
            )
            .with_layer(
                Layer::ellipse(
                    NodeId::new("screen").unwrap(),
                    Rect::new(34.0, 28.0, 12.0, 10.0),
                    Color::from_srgba8(40, 200, 140, 180),
                )
                .with_blend(BlendMode::Screen),
            )
            .with_layer(
                Layer::solid(
                    NodeId::new("add").unwrap(),
                    Rect::new(38.0, 18.0, 8.0, 8.0),
                    Color::from_srgba8(80, 80, 80, 160),
                )
                .with_blend(BlendMode::Add)
                .with_clip(Rect::new(38.0, 18.0, 6.0, 8.0)),
            )
            .with_layer(
                Layer::solid(
                    NodeId::new("overlay").unwrap(),
                    Rect::new(4.0, 30.0, 18.0, 8.0),
                    Color::from_srgba8(180, 180, 180, 200),
                )
                .with_blend(BlendMode::Overlay),
            )
            .with_layer(
                Layer::group(
                    NodeId::new("group").unwrap(),
                    vec![
                        Layer::rounded(
                            NodeId::new("group-a").unwrap(),
                            Rect::new(14.0, 22.0, 14.0, 10.0),
                            Color::from_srgba8(255, 90, 40, 230),
                            3.0,
                        ),
                        Layer::stroke(
                            NodeId::new("group-b").unwrap(),
                            Rect::new(14.0, 22.0, 14.0, 10.0),
                            Color::WHITE,
                            2.0,
                            crate::StrokeShape::RoundedRect { radius: 3.0 },
                        ),
                    ],
                )
                .with_opacity(0.7)
                .with_blend(BlendMode::Screen)
                .with_clip(Rect::new(12.0, 20.0, 18.0, 14.0)),
            );
        let Some(outcome) = gpu_outcome(&list) else {
            return;
        };
        assert_eq!(outcome.backend, Backend::Gpu, "{:?}", outcome.warnings);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let cpu = CpuRenderer::render(&list).unwrap();
        assert_close(&outcome.frame, &cpu, 6);
    }

    #[test]
    fn gpu_matches_cpu_for_native_gradient_alpha_and_continuity() {
        use crate::display::{
            Gradient, GradientGeometry, GradientShape, GradientStop, RadialShape,
        };
        let blue = Color::from_srgba8(0x2e, 0x6b, 0xff, 255);
        let clear_blue = Color::from_srgba8(0x2e, 0x6b, 0xff, 0);
        let black = Color::from_srgba8(0, 0, 0, 255);
        let fade = vec![
            GradientStop {
                color: blue,
                position: Some(0.0),
            },
            GradientStop {
                color: clear_blue,
                position: Some(1.0),
            },
        ];
        let opaque = vec![
            GradientStop {
                color: blue,
                position: Some(0.0),
            },
            GradientStop {
                color: black,
                position: Some(1.0),
            },
        ];
        let list = DisplayList::new(112, 72)
            .with_layer(Layer::gradient(
                NodeId::new("linear-fade").unwrap(),
                Rect::new(4.0, 4.0, 48.0, 28.0),
                Gradient::new(
                    GradientGeometry::Linear { angle_deg: 90.0 },
                    fade.clone(),
                ),
            ))
            .with_layer(Layer::gradient(
                NodeId::new("radial-fade").unwrap(),
                Rect::new(60.0, 4.0, 40.0, 40.0),
                Gradient::new(
                    GradientGeometry::Radial {
                        shape: RadialShape::Ellipse,
                        center: ninocut_core::Vec2::new(20.0, 20.0),
                    },
                    fade,
                )
                .with_shape(GradientShape::Ellipse),
            ))
            .with_layer(Layer::gradient(
                NodeId::new("linear-opaque").unwrap(),
                Rect::new(4.0, 40.0, 48.0, 28.0),
                Gradient::new(
                    GradientGeometry::Linear { angle_deg: 45.0 },
                    opaque.clone(),
                ),
            ))
            .with_layer(Layer::gradient(
                NodeId::new("radial-opaque").unwrap(),
                Rect::new(60.0, 40.0, 40.0, 28.0),
                Gradient::new(
                    GradientGeometry::Radial {
                        shape: RadialShape::Circle,
                        center: ninocut_core::Vec2::new(20.0, 14.0),
                    },
                    opaque,
                )
                .with_shape(GradientShape::Ellipse),
            ));
        let Some(outcome) = gpu_outcome(&list) else {
            return;
        };
        assert_eq!(outcome.backend, Backend::Gpu, "{:?}", outcome.warnings);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let cpu = CpuRenderer::render(&list).unwrap();
        for y in 0..cpu.height() {
            for x in 0..cpu.width() {
                let expected = cpu.pixel(x, y).unwrap();
                let actual = outcome.frame.pixel(x, y).unwrap();
                for channel in 0..4 {
                    // Straight RGB in (near-)transparent pixels is not
                    // observable when 8-bit alpha is 0..=2.
                    if channel < 3 && actual[3] <= 2 && expected[3] <= 2 {
                        continue;
                    }
                    assert!(
                        actual[channel].abs_diff(expected[channel]) <= 6,
                        "GPU/CPU gradient mismatch at ({x},{y}) channel {channel}: {actual:?} vs {expected:?}"
                    );
                }
            }
        }

        let frame = &outcome.frame;
        let left = frame.pixel(4, 18).unwrap();
        let middle = frame.pixel(28, 18).unwrap();
        let right = frame.pixel(51, 18).unwrap();
        assert!(left[3] >= 240, "GPU linear fade inner alpha {left:?}");
        assert!(
            (110..=140).contains(&middle[3]),
            "GPU linear fade mid alpha {}",
            middle[3]
        );
        assert!(right[3] <= 15, "GPU linear fade outer alpha {right:?}");
        for x in 4..51 {
            let a = frame.pixel(x, 18).unwrap();
            let b = frame.pixel(x + 1, 18).unwrap();
            assert!(
                a[3].abs_diff(b[3]) <= 8,
                "GPU linear fade alpha seam at {x}: {a:?} {b:?}"
            );
        }
        for x in [8u32, 20, 32] {
            let top = frame.pixel(x, 8).unwrap();
            let bottom = frame.pixel(x, 28).unwrap();
            assert!(
                top[3].abs_diff(bottom[3]) <= 2,
                "GPU linear fade changed vertically: {top:?} {bottom:?}"
            );
        }

        // Radial fade: center opaque, visible ellipse edge partially faded,
        // outside transparent.
        let radial_center = frame.pixel(80, 24).unwrap();
        let radial_edge = frame.pixel(60, 24).unwrap();
        let radial_outside = frame.pixel(58, 24).unwrap();
        assert!(
            radial_center[3] >= 240,
            "GPU radial fade center alpha {radial_center:?}"
        );
        assert!(
            (45..=95).contains(&radial_edge[3]),
            "GPU radial fade edge alpha {}",
            radial_edge[3]
        );
        assert_eq!(radial_outside[3], 0);

        // Opaque radial gradient stays symmetric across the center row.
        let left_center = frame.pixel(79, 54).unwrap();
        let right_center = frame.pixel(80, 54).unwrap();
        assert!(
            left_center[2].abs_diff(right_center[2]) <= 4
                && left_center[3].abs_diff(right_center[3]) <= 4,
            "GPU radial center seam: {left_center:?} {right_center:?}"
        );
        assert!(
            left_center[2] >= 235 && right_center[2] >= 235,
            "GPU radial center not bright: {left_center:?} {right_center:?}"
        );
        let outer = frame.pixel(61, 54).unwrap();
        assert!(
            outer[2] < left_center[2],
            "GPU radial gradient flat: center {left_center:?} outer {outer:?}"
        );
        for x in 61..99 {
            let a = frame.pixel(x, 54).unwrap();
            let b = frame.pixel(x + 1, 54).unwrap();
            assert!(
                a[2].abs_diff(b[2]) <= 14,
                "GPU radial seam jump at {x}: {a:?} {b:?}"
            );
        }
    }

    #[test]
    fn gpu_matches_cpu_for_effects_masks_and_nested_groups() {
        use crate::display::{
            Affine, LayerMask, MaskCombine, MaskShape,
        };
        let mask = LayerMask {
            shape: MaskShape::Rect {
                x: 0.0,
                y: 0.0,
                width: 22.0,
                height: 18.0,
                corner_radius: 4.0,
            },
            affine: Affine {
                tx: 10.0,
                ty: 8.0,
                ..Affine::IDENTITY
            },
            feather: 2.5,
            invert: false,
            opacity: 0.8,
            mode: MaskCombine::Add,
        };
        let list = DisplayList::new(48, 40)
            .with_background(Color::from_srgba8(18, 22, 34, 255))
            .with_layer(
                Layer::solid(
                    NodeId::new("blur").unwrap(),
                    Rect::new(4.0, 4.0, 14.0, 10.0),
                    Color::from_srgba8(240, 210, 80, 230),
                )
                .with_effect(LayerEffect::Blur { radius: 3.0 }),
            )
            .with_layer(
                Layer::ellipse(
                    NodeId::new("glow").unwrap(),
                    Rect::new(24.0, 5.0, 12.0, 12.0),
                    Color::WHITE,
                )
                .with_effect(LayerEffect::Glow {
                    color: Color::from_srgba8(255, 50, 110, 255),
                    radius: 4.0,
                    intensity: 0.9,
                }),
            )
            .with_layer(
                Layer::rounded(
                    NodeId::new("shadow").unwrap(),
                    Rect::new(6.0, 22.0, 18.0, 10.0),
                    Color::from_srgba8(80, 200, 130, 240),
                    3.0,
                )
                .with_transform(ninocut_core::Transform {
                    position: ninocut_core::Vec3::new(2.0, 1.0, 0.0),
                    rotation: ninocut_core::Vec3::new(0.0, 0.0, 17.0),
                    scale: ninocut_core::Vec3::new(1.1, 0.9, 1.0),
                    anchor: ninocut_core::Vec2::new(0.5, 0.5),
                })
                .with_effect(LayerEffect::Shadow {
                    color: Color::new(0.0, 0.0, 0.0, 0.65),
                    offset: ninocut_core::Vec2::new(5.0, -3.0),
                    blur: 3.0,
                }),
            )
            .with_layer(
                Layer::solid(
                    NodeId::new("ordered-chain").unwrap(),
                    Rect::new(30.0, 22.0, 12.0, 10.0),
                    Color::from_srgba8(220, 90, 130, 220),
                )
                .with_mask(mask)
                .with_effects(vec![
                    LayerEffect::Shadow {
                        color: Color::new(0.0, 0.0, 0.0, 0.55),
                        offset: ninocut_core::Vec2::new(3.0, 2.0),
                        blur: 2.0,
                    },
                    LayerEffect::Glow {
                        color: Color::from_srgba8(80, 210, 255, 255),
                        radius: 3.0,
                        intensity: 0.6,
                    },
                    LayerEffect::Blur { radius: 2.0 },
                    LayerEffect::ColorAdjust {
                        brightness: 1.1,
                        contrast: 0.95,
                        saturation: 0.5,
                    },
                ]),
            )
            .with_layer(
                Layer::group(
                    NodeId::new("outer-group").unwrap(),
                    vec![Layer::group(
                        NodeId::new("inner-group").unwrap(),
                        vec![Layer::rounded(
                            NodeId::new("inner-card").unwrap(),
                            Rect::new(16.0, 24.0, 14.0, 10.0),
                            Color::from_srgba8(250, 250, 250, 230),
                            3.0,
                        )
                        .with_effect(LayerEffect::Shadow {
                            color: Color::new(0.0, 0.0, 0.0, 0.5),
                            offset: ninocut_core::Vec2::new(2.0, 3.0),
                            blur: 2.0,
                        })],
                    )
                    .with_effect(LayerEffect::Blur { radius: 2.0 })],
                )
                .with_effect(LayerEffect::Glow {
                    color: Color::from_srgba8(0, 255, 200, 255),
                    radius: 3.0,
                    intensity: 0.5,
                })
                .with_opacity(0.85),
            )
            .with_layer(
                Layer::solid(
                    NodeId::new("edge-shadow").unwrap(),
                    Rect::new(56.0, 28.0, 8.0, 8.0),
                    Color::WHITE,
                )
                .with_effect(LayerEffect::Shadow {
                    color: Color::new(0.0, 0.0, 0.0, 0.8),
                    offset: ninocut_core::Vec2::new(12.0, 10.0),
                    blur: 3.0,
                }),
            );
        let Some(outcome) = gpu_outcome(&list) else {
            return;
        };
        assert_eq!(outcome.backend, Backend::Gpu, "{:?}", outcome.warnings);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let cpu = CpuRenderer::render(&list).unwrap();
        assert_close(&outcome.frame, &cpu, 8);
    }

    #[test]
    fn gpu_render_region_crops_the_rendered_effects_exactly() {
        let numeric_id = |name: &str| NodeId::new(name).unwrap();
        let list = DisplayList::new(40, 32).with_layer(
            Layer::solid(
                numeric_id("card"),
                Rect::new(8.0, 6.0, 14.0, 12.0),
                Color::from_srgba8(255, 80, 40, 240),
            )
            .with_effect(LayerEffect::Blur { radius: 3.0 }),
        );
        let Some(renderer) = gpu_facade_for_test() else {
            return;
        };
        let full = renderer.render_outcome(&list).unwrap();
        assert_eq!(full.backend, Backend::Gpu, "{:?}", full.warnings);
        let region = ninocut_core::Rect::new(6.0, 4.0, 18.0, 16.0);
        let outcome = renderer.render_region_outcome(&list, region).unwrap();
        assert_eq!(outcome.backend, Backend::Gpu, "{:?}", outcome.warnings);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let pixels = crate::PixelRect::from_rect(region, 40, 32).unwrap();
        assert_eq!(
            outcome.frame.pixels(),
            full.frame.crop(pixels).unwrap().pixels()
        );
    }

    #[test]
    fn gpu_required_adapter_smoke_renders_region_deterministically() {
        let Some(renderer) = gpu_facade_for_test() else {
            return;
        };
        eprintln!(
            "GPU 2D required-adapter smoke adapter: {}",
            renderer.adapter_name().unwrap_or("unknown")
        );
        let list = DisplayList::new(48, 32)
            .with_background(Color::from_srgba8(12, 18, 28, 255))
            .with_layer(
                Layer::rounded(
                    NodeId::new("smoke-card").unwrap(),
                    Rect::new(8.0, 6.0, 20.0, 14.0),
                    Color::from_srgba8(240, 130, 50, 235),
                    4.0,
                )
                .with_effect(LayerEffect::Blur { radius: 2.0 }),
            );
        let first = renderer.render_outcome(&list).unwrap();
        assert_eq!(first.backend, Backend::Gpu, "{:?}", first.warnings);
        assert!(first.warnings.is_empty(), "{:?}", first.warnings);
        let second = renderer.render_outcome(&list).unwrap();
        assert_eq!(
            first.frame.pixels(),
            second.frame.pixels(),
            "2D GPU rendering must be deterministic on a fixed adapter"
        );
        let region = Rect::new(5.0, 4.0, 22.0, 18.0);
        let outcome = renderer.render_region_outcome(&list, region).unwrap();
        assert_eq!(outcome.backend, Backend::Gpu, "{:?}", outcome.warnings);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let pixels = crate::PixelRect::from_rect(region, 48, 32).unwrap();
        assert_eq!(
            outcome.frame.pixels(),
            first.frame.crop(pixels).unwrap().pixels()
        );
        eprintln!("GPU 2D required-adapter smoke test executed");
    }

    #[test]
    fn gpu_region_matches_full_crop_for_all_effects_masks_and_groups() {
        use crate::display::{
            Affine, FillRule, Gradient, GradientGeometry, GradientShape, GradientStop, LayerMask,
            MaskCombine, MaskShape, Paint, PathContour, PathShape, RadialShape,
        };
        let stops = vec![
            GradientStop {
                color: Color::from_srgba8(255, 60, 20, 255),
                position: Some(0.0),
            },
            GradientStop {
                color: Color::from_srgba8(20, 80, 255, 180),
                position: Some(1.0),
            },
        ];
        let triangle = PathShape {
            contours: vec![PathContour {
                points: vec![
                    ninocut_core::Vec2::new(4.0, 4.0),
                    ninocut_core::Vec2::new(28.0, 9.0),
                    ninocut_core::Vec2::new(15.0, 27.0),
                ],
                closed: true,
            }],
            fill_rule: FillRule::NonZero,
        };
        let rect_mask = LayerMask {
            shape: MaskShape::Rect {
                x: 0.0,
                y: 0.0,
                width: 22.0,
                height: 18.0,
                corner_radius: 4.0,
            },
            affine: Affine {
                tx: 8.0,
                ty: 8.0,
                ..Affine::IDENTITY
            },
            feather: 2.0,
            invert: false,
            opacity: 0.85,
            mode: MaskCombine::Add,
        };
        let polygon_mask = LayerMask {
            shape: MaskShape::Polygon {
                points: vec![
                    ninocut_core::Vec2::new(0.0, 0.0),
                    ninocut_core::Vec2::new(24.0, 0.0),
                    ninocut_core::Vec2::new(12.0, 22.0),
                ],
            },
            affine: Affine {
                tx: 24.0,
                ty: 12.0,
                ..Affine::IDENTITY
            },
            feather: 1.5,
            invert: false,
            opacity: 1.0,
            mode: MaskCombine::Intersect,
        };
        let mut image = Frame::filled(3, 2, Color::from_srgba8(220, 80, 40, 255)).unwrap();
        image.set_pixel(1, 0, [30, 220, 100, 180]);
        image.set_pixel(2, 1, [40, 60, 240, 120]);
        let image = std::sync::Arc::new(image);
        let list = DisplayList::new(64, 48)
            .with_background(Color::from_srgba8(18, 22, 34, 255))
            .with_layer(
                Layer::gradient(
                    NodeId::new("linear").unwrap(),
                    Rect::new(4.0, 4.0, 24.0, 16.0),
                    Gradient::new(GradientGeometry::Linear { angle_deg: 35.0 }, stops.clone())
                        .with_radius(4.0)
                        .with_shape(GradientShape::RoundedRect),
                )
                .with_opacity(0.85),
            )
            .with_layer(
                Layer::gradient(
                    NodeId::new("radial").unwrap(),
                    Rect::new(6.0, 24.0, 22.0, 16.0),
                    Gradient::new(
                        GradientGeometry::Radial {
                            shape: RadialShape::Ellipse,
                            center: ninocut_core::Vec2::new(9.0, 6.0),
                        },
                        stops,
                    )
                    .with_shape(GradientShape::Ellipse),
                )
                .with_effect(LayerEffect::ColorAdjust {
                    brightness: 1.1,
                    contrast: 0.95,
                    saturation: 0.6,
                }),
            )
            .with_layer(
                Layer::path_fill(
                    NodeId::new("path-fill").unwrap(),
                    Rect::new(8.0, 8.0, 28.0, 24.0),
                    triangle.clone(),
                    Paint::Solid(Color::from_srgba8(70, 200, 240, 220)),
                )
                .with_effect(LayerEffect::Blur { radius: 2.0 }),
            )
            .with_layer(
                Layer::path_stroke(
                    NodeId::new("path-stroke").unwrap(),
                    Rect::new(16.0, 12.0, 26.0, 22.0),
                    triangle,
                    3.0,
                    Paint::Gradient(Gradient::new(
                        GradientGeometry::Linear { angle_deg: 45.0 },
                        vec![
                            GradientStop {
                                color: Color::from_srgba8(250, 250, 250, 255),
                                position: Some(0.0),
                            },
                            GradientStop {
                                color: Color::from_srgba8(30, 30, 30, 255),
                                position: Some(1.0),
                            },
                        ],
                    )),
                ),
            )
            .with_layer(
                Layer::ellipse(
                    NodeId::new("masked-glow").unwrap(),
                    Rect::new(38.0, 5.0, 16.0, 14.0),
                    Color::WHITE,
                )
                .with_mask(rect_mask)
                .with_effects(vec![
                    LayerEffect::Glow {
                        color: Color::from_srgba8(255, 50, 110, 255),
                        radius: 3.0,
                        intensity: 0.8,
                    },
                    LayerEffect::Shadow {
                        color: Color::new(0.0, 0.0, 0.0, 0.5),
                        offset: ninocut_core::Vec2::new(3.0, 2.0),
                        blur: 2.0,
                    },
                ]),
            )
            .with_layer(
                Layer::image(
                    NodeId::new("image").unwrap(),
                    Rect::new(46.0, 24.0, 10.0, 8.0),
                    image,
                )
                .with_transform(ninocut_core::Transform {
                    position: ninocut_core::Vec3::new(1.0, 2.0, 0.0),
                    rotation: ninocut_core::Vec3::new(0.0, 0.0, -12.0),
                    scale: ninocut_core::Vec3::new(1.2, 0.9, 1.0),
                    anchor: ninocut_core::Vec2::new(0.5, 0.5),
                })
                .with_opacity(0.9),
            )
            .with_layer(
                Layer::rounded(
                    NodeId::new("multiply").unwrap(),
                    Rect::new(40.0, 26.0, 14.0, 12.0),
                    Color::from_srgba8(180, 120, 200, 200),
                    2.0,
                )
                .with_blend(BlendMode::Multiply),
            )
            .with_layer(
                Layer::solid(
                    NodeId::new("masked-polygon").unwrap(),
                    Rect::new(26.0, 18.0, 26.0, 22.0),
                    Color::from_srgba8(240, 230, 70, 230),
                )
                .with_mask(polygon_mask)
                .with_blend(BlendMode::Add)
                .with_clip(Rect::new(26.0, 18.0, 22.0, 20.0)),
            )
            .with_layer(
                Layer::group(
                    NodeId::new("outer-group").unwrap(),
                    vec![Layer::group(
                        NodeId::new("inner-group").unwrap(),
                        vec![Layer::rounded(
                            NodeId::new("inner-card").unwrap(),
                            Rect::new(20.0, 26.0, 16.0, 12.0),
                            Color::from_srgba8(250, 250, 250, 230),
                            3.0,
                        )
                        .with_effect(LayerEffect::Shadow {
                            color: Color::new(0.0, 0.0, 0.0, 0.5),
                            offset: ninocut_core::Vec2::new(2.0, 3.0),
                            blur: 2.0,
                        })],
                    )
                    .with_effect(LayerEffect::Blur { radius: 2.0 })],
                )
                .with_effect(LayerEffect::Glow {
                    color: Color::from_srgba8(0, 255, 200, 255),
                    radius: 3.0,
                    intensity: 0.5,
                })
                .with_opacity(0.85)
                .with_blend(BlendMode::Screen),
            );
        let Some(renderer) = gpu_facade_for_test() else {
            return;
        };
        let full = renderer.render_outcome(&list).unwrap();
        assert_eq!(full.backend, Backend::Gpu, "{:?}", full.warnings);
        assert!(full.warnings.is_empty(), "{:?}", full.warnings);
        let cpu_full = CpuRenderer::render(&list).unwrap();
        assert_close(&full.frame, &cpu_full, 8);
        for region in [
            Rect::new(4.0, 4.0, 28.0, 22.0),
            Rect::new(24.0, 16.0, 30.0, 24.0),
            Rect::new(40.0, 26.0, 24.0, 22.0),
            Rect::new(0.0, 0.0, 64.0, 48.0),
        ] {
            let outcome = renderer.render_region_outcome(&list, region).unwrap();
            assert_eq!(outcome.backend, Backend::Gpu, "{:?}", outcome.warnings);
            assert!(
                outcome.warnings.is_empty(),
                "GPU region render unexpectedly fell back: {:?}",
                outcome.warnings
            );
            let pixels = crate::PixelRect::from_rect(region, 64, 48).unwrap();
            assert_eq!(
                outcome.frame.width(),
                pixels.width,
                "region width for {region:?}"
            );
            assert_eq!(
                outcome.frame.height(),
                pixels.height,
                "region height for {region:?}"
            );
            assert_eq!(
                outcome.frame.pixels(),
                full.frame.crop(pixels).unwrap().pixels(),
                "GPU region {region:?} differed from the full GPU crop"
            );
            let cpu_region = CpuRenderer::render_region(&list, pixels).unwrap();
            assert_close(&outcome.frame, &cpu_region, 8);
        }
    }

    struct RecordingHost {
        calls: RefCell<Vec<(NodeId, usize, u64, u32, u32)>>,
    }

    impl RecordingHost {
        fn new() -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl PluginEffectHost for RecordingHost {
        fn apply(
            &self,
            _effect: &LayerPluginEffect,
            context: &PluginEffectContext,
            frame: &Frame,
        ) -> RenderResult<Frame> {
            self.calls.borrow_mut().push((
                context.node.clone(),
                context.effect_index,
                context.frame_index,
                frame.width(),
                frame.height(),
            ));
            let mut output = frame.clone();
            for pixel in output.pixels_mut().chunks_exact_mut(4) {
                if pixel[3] > 0 {
                    pixel[0] = 0;
                }
            }
            Ok(output)
        }
    }

    struct FillHost {
        calls: RefCell<Vec<(u32, u32)>>,
    }

    impl FillHost {
        fn new() -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl PluginEffectHost for FillHost {
        fn apply(
            &self,
            _effect: &LayerPluginEffect,
            _context: &PluginEffectContext,
            frame: &Frame,
        ) -> RenderResult<Frame> {
            self.calls.borrow_mut().push((frame.width(), frame.height()));
            let mut output = frame.clone();
            for pixel in output.pixels_mut().chunks_exact_mut(4) {
                pixel.copy_from_slice(&[255, 0, 255, 255]);
            }
            Ok(output)
        }
    }

    struct ChainOrderHost {
        calls: RefCell<Vec<(String, usize, u64, u32, u32)>>,
    }

    impl ChainOrderHost {
        fn new() -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl PluginEffectHost for ChainOrderHost {
        fn apply(
            &self,
            effect: &LayerPluginEffect,
            context: &PluginEffectContext,
            frame: &Frame,
        ) -> RenderResult<Frame> {
            self.calls.borrow_mut().push((
                effect.plugin.clone(),
                context.effect_index,
                context.frame_index,
                frame.width(),
                frame.height(),
            ));
            let mut output = frame.clone();
            for pixel in output.pixels_mut().chunks_exact_mut(4) {
                if pixel[3] == 0 {
                    continue;
                }
                match effect.plugin.as_str() {
                    "com.example.zero-red" => pixel[0] = 0,
                    "com.example.green-from-red" => pixel[1] = pixel[0],
                    _ => {}
                }
            }
            Ok(output)
        }
    }

    struct WrongSizeHost;

    impl PluginEffectHost for WrongSizeHost {
        fn apply(
            &self,
            _effect: &LayerPluginEffect,
            _context: &PluginEffectContext,
            _frame: &Frame,
        ) -> RenderResult<Frame> {
            Frame::new(1, 1)
        }
    }

    struct RejectMediaHost {
        calls: Cell<usize>,
    }

    impl PluginEffectHost for RejectMediaHost {
        fn apply(
            &self,
            _effect: &LayerPluginEffect,
            _context: &PluginEffectContext,
            _frame: &Frame,
        ) -> RenderResult<Frame> {
            self.calls.set(self.calls.get() + 1);
            Err(RenderError::invalid(
                "node plugin effect is an audio effect; image effect required",
            ))
        }
    }

    fn plugin_effect(plugin: &str, padding: f32) -> LayerPluginEffect {
        LayerPluginEffect {
            plugin: plugin.to_owned(),
            params: serde_json::json!({}),
            padding,
        }
    }

    #[test]
    fn gpu_plugin_effects_render_on_gpu_without_fallback_warning() {
        let Some(renderer) = gpu_facade_for_test() else {
            return;
        };
        let host = RecordingHost::new();
        let node_id = NodeId::new("box").unwrap();
        let list = DisplayList::new(8, 8)
            .with_frame_index(7)
            .with_layer(
                Layer::solid(
                    node_id.clone(),
                    Rect::new(0.0, 0.0, 8.0, 8.0),
                    Color::from_srgba8(255, 0, 0, 255),
                )
                .with_plugin_effect(plugin_effect("com.example.tint", 0.0)),
            );
        let outcome = renderer
            .render_outcome_with_plugins(&list, Some(&host))
            .unwrap();
        assert_eq!(outcome.backend, Backend::Gpu, "{:?}", outcome.warnings);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let expected =
            CpuRenderer::render_with_plugins(&list, Some(&RecordingHost::new())).unwrap();
        assert_eq!(outcome.frame.pixels(), expected.pixels());
        assert_eq!(outcome.frame.pixel(4, 4), Some([0, 0, 0, 255]));
        assert_eq!(
            host.calls.borrow().as_slice(),
            &[(node_id, 0usize, 7u64, 8u32, 8u32)]
        );

        let error = renderer.render_outcome(&list).unwrap_err();
        match error {
            RenderError::Invalid(message) => {
                assert!(message.contains("no plugin host"), "{message}");
            }
            other => panic!("expected RenderError::Invalid, got {other:?}"),
        }
        let error = renderer
            .render_outcome_with_plugins(&list, Some(&WrongSizeHost))
            .unwrap_err();
        match error {
            RenderError::Invalid(message) => {
                assert!(message.contains("expected 8x8"), "{message}");
                assert!(message.contains("returned"), "{message}");
            }
            other => panic!("expected RenderError::Invalid, got {other:?}"),
        }
    }

    #[test]
    fn gpu_plugin_effect_host_errors_propagate_without_cpu_retry() {
        let Some(renderer) = gpu_facade_for_test() else {
            return;
        };
        let list = DisplayList::new(4, 4).with_layer(
            Layer::solid(
                NodeId::new("box").unwrap(),
                Rect::new(0.0, 0.0, 2.0, 2.0),
                Color::WHITE,
            )
            .with_plugin_effect(plugin_effect("com.example.audio", 0.0)),
        );
        let host = RejectMediaHost { calls: Cell::new(0) };
        let error = renderer
            .render_outcome_with_plugins(&list, Some(&host))
            .unwrap_err();
        match error {
            RenderError::Invalid(message) => {
                assert!(message.contains("audio effect"), "{message}");
            }
            other => panic!("expected RenderError::Invalid, got {other:?}"),
        }
        assert_eq!(
            host.calls.get(),
            1,
            "host failure must propagate without a CPU retry"
        );
        let error = renderer
            .render_region_outcome(&list, Rect::new(0.0, 0.0, 2.0, 2.0))
            .unwrap_err();
        match error {
            RenderError::Invalid(message) => {
                assert!(message.contains("no plugin host"), "{message}");
            }
            other => panic!("expected RenderError::Invalid, got {other:?}"),
        }
    }

    #[test]
    fn gpu_plugin_effect_padding_matches_cpu_and_uses_bounded_scratch() {
        let Some(renderer) = gpu_facade_for_test() else {
            return;
        };
        let host = FillHost::new();
        let list = DisplayList::new(6, 6).with_layer(
            Layer::solid(
                NodeId::new("box").unwrap(),
                Rect::new(1.0, 1.0, 2.0, 2.0),
                Color::from_srgba8(255, 0, 0, 255),
            )
            .with_plugin_effect(plugin_effect("com.example.fill", 1.0)),
        );
        let outcome = renderer
            .render_outcome_with_plugins(&list, Some(&host))
            .unwrap();
        assert_eq!(outcome.backend, Backend::Gpu, "{:?}", outcome.warnings);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        assert_eq!(host.calls.borrow().as_slice(), &[(4u32, 4u32)]);
        let expected =
            CpuRenderer::render_with_plugins(&list, Some(&FillHost::new())).unwrap();
        assert_eq!(
            outcome.frame.pixels(),
            expected.pixels(),
            "GPU plugin padding output must match the CPU reference bytes"
        );
        assert_eq!(outcome.frame.pixel(0, 0), Some([255, 0, 255, 255]));
        assert_eq!(outcome.frame.pixel(3, 3), Some([255, 0, 255, 255]));
        assert_eq!(outcome.frame.pixel(4, 4), Some([0, 0, 0, 0]));
    }

    #[test]
    fn gpu_plugin_effects_on_groups_and_nested_groups_match_cpu() {
        let Some(renderer) = gpu_facade_for_test() else {
            return;
        };
        let host = RecordingHost::new();
        let red = Layer::solid(
            NodeId::new("red").unwrap(),
            Rect::new(0.0, 0.0, 2.0, 2.0),
            Color::from_srgba8(255, 0, 0, 255),
        );
        let green = Layer::solid(
            NodeId::new("green").unwrap(),
            Rect::new(2.0, 0.0, 2.0, 2.0),
            Color::from_srgba8(0, 255, 0, 255),
        );
        let inner = Layer::group(NodeId::new("inner").unwrap(), vec![red, green])
            .with_plugin_effect(plugin_effect("com.example.inner", 0.0));
        let outer = Layer::group(NodeId::new("outer").unwrap(), vec![inner])
            .with_plugin_effect(plugin_effect("com.example.outer", 0.0));
        let list = DisplayList::new(4, 4).with_layer(outer);
        let outcome = renderer
            .render_outcome_with_plugins(&list, Some(&host))
            .unwrap();
        assert_eq!(outcome.backend, Backend::Gpu, "{:?}", outcome.warnings);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let expected =
            CpuRenderer::render_with_plugins(&list, Some(&RecordingHost::new())).unwrap();
        assert_eq!(outcome.frame.pixels(), expected.pixels());
        assert_eq!(outcome.frame.pixel(0, 0), Some([0, 0, 0, 255]));
        assert_eq!(outcome.frame.pixel(2, 0), Some([0, 255, 0, 255]));
        let expected_calls: Vec<(NodeId, usize, u64, u32, u32)> = vec![
            (NodeId::new("inner").unwrap(), 0usize, 0u64, 4u32, 2u32),
            (NodeId::new("outer").unwrap(), 0usize, 0u64, 4u32, 4u32),
        ];
        assert_eq!(host.calls.borrow().as_slice(), expected_calls.as_slice());

        let region_host = RecordingHost::new();
        let region = Rect::new(0.0, 0.0, 3.0, 2.0);
        let region_outcome = renderer
            .render_region_outcome_with_plugins(&list, region, Some(&region_host))
            .unwrap();
        assert_eq!(
            region_outcome.backend,
            Backend::Gpu,
            "{:?}",
            region_outcome.warnings
        );
        assert!(
            region_outcome.warnings.is_empty(),
            "{:?}",
            region_outcome.warnings
        );
        let pixels = crate::PixelRect::from_rect(region, 4, 4).unwrap();
        assert_eq!(
            region_outcome.frame.pixels(),
            outcome.frame.crop(pixels).unwrap().pixels()
        );
        assert_eq!(
            region_host.calls.borrow().as_slice(),
            expected_calls.as_slice()
        );
    }

    #[test]
    fn gpu_native_and_plugin_effect_chain_matches_cpu_and_region_crop() {
        let Some(renderer) = gpu_facade_for_test() else {
            return;
        };
        let host = ChainOrderHost::new();
        let list = DisplayList::new(12, 10)
            .with_frame_index(3)
            .with_layer(
                Layer::solid(
                    NodeId::new("chained").unwrap(),
                    Rect::new(2.0, 2.0, 6.0, 5.0),
                    Color::from_srgba8(200, 120, 60, 255),
                )
                .with_effect(LayerEffect::ColorAdjust {
                    brightness: 0.5,
                    contrast: 1.0,
                    saturation: 1.0,
                })
                .with_plugin_effects(vec![
                    plugin_effect("com.example.zero-red", 0.0),
                    plugin_effect("com.example.green-from-red", 0.0),
                ]),
            );
        let outcome = renderer
            .render_outcome_with_plugins(&list, Some(&host))
            .unwrap();
        assert_eq!(outcome.backend, Backend::Gpu, "{:?}", outcome.warnings);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let cpu_host = ChainOrderHost::new();
        let cpu = CpuRenderer::render_with_plugins(&list, Some(&cpu_host)).unwrap();
        assert_close(&outcome.frame, &cpu, 8);
        let calls = host.calls.borrow().clone();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, "com.example.zero-red");
        assert_eq!(calls[0].1, 0);
        assert_eq!(calls[0].2, 3);
        assert_eq!(calls[1].0, "com.example.green-from-red");
        assert_eq!(calls[1].1, 1);
        assert_eq!(calls[1].2, 3);
        assert_eq!(calls, cpu_host.calls.borrow().clone());
        let pixel = outcome.frame.pixel(4, 4).unwrap();
        assert_eq!(pixel[0], 0, "pixel {pixel:?}");
        assert_eq!(pixel[1], 0, "pixel {pixel:?}");
        assert!(pixel[2] > 0, "pixel {pixel:?}");

        let region_host = ChainOrderHost::new();
        let region = Rect::new(1.0, 1.0, 8.0, 7.0);
        let region_outcome = renderer
            .render_region_outcome_with_plugins(&list, region, Some(&region_host))
            .unwrap();
        assert_eq!(
            region_outcome.backend,
            Backend::Gpu,
            "{:?}",
            region_outcome.warnings
        );
        assert!(
            region_outcome.warnings.is_empty(),
            "{:?}",
            region_outcome.warnings
        );
        let pixels = crate::PixelRect::from_rect(region, 12, 10).unwrap();
        assert_eq!(
            region_outcome.frame.pixels(),
            outcome.frame.crop(pixels).unwrap().pixels()
        );
        assert_eq!(region_host.calls.borrow().as_slice(), calls.as_slice());
    }

    #[test]
    fn gpu_plugin_effect_region_render_matches_full_gpu_crop_exactly() {
        let Some(renderer) = gpu_facade_for_test() else {
            return;
        };
        let list = DisplayList::new(14, 12)
            .with_background(Color::BLACK)
            .with_layer(
                Layer::solid(
                    NodeId::new("box").unwrap(),
                    Rect::new(2.0, 2.0, 4.0, 4.0),
                    Color::from_srgba8(255, 0, 0, 255),
                )
                .with_plugin_effect(plugin_effect("com.example.fill", 2.0)),
            );
        let full = renderer
            .render_outcome_with_plugins(&list, Some(&FillHost::new()))
            .unwrap();
        assert_eq!(full.backend, Backend::Gpu, "{:?}", full.warnings);
        assert!(full.warnings.is_empty(), "{:?}", full.warnings);
        assert_eq!(full.frame.pixel(8, 8), Some([0, 0, 0, 255]));
        let region = Rect::new(0.0, 0.0, 12.0, 10.0);
        let region_host = FillHost::new();
        let region_outcome = renderer
            .render_region_outcome_with_plugins(&list, region, Some(&region_host))
            .unwrap();
        assert_eq!(
            region_outcome.backend,
            Backend::Gpu,
            "{:?}",
            region_outcome.warnings
        );
        assert!(
            region_outcome.warnings.is_empty(),
            "{:?}",
            region_outcome.warnings
        );
        let pixels = crate::PixelRect::from_rect(region, 14, 12).unwrap();
        assert_eq!(
            region_outcome.frame.pixels(),
            full.frame.crop(pixels).unwrap().pixels()
        );
        assert_eq!(region_outcome.frame.pixel(0, 0), Some([255, 0, 255, 255]));
        assert_eq!(region_outcome.frame.pixel(8, 0), Some([0, 0, 0, 255]));
        assert_eq!(region_host.calls.borrow().as_slice(), &[(8u32, 8u32)]);
    }

    #[test]
    fn gpu_track_mattes_match_cpu_and_region_crops() {
        use crate::display::{
            Affine, LayerMatte, LayerMask, MaskCombine, MaskShape, MatteMode,
        };

        let Some(renderer) = gpu_facade_for_test() else {
            return;
        };
        let matte = Layer::group(
            NodeId::new("matte").unwrap(),
            vec![
                Layer::solid(
                    NodeId::new("white").unwrap(),
                    Rect::new(0.0, 0.0, 8.0, 8.0),
                    Color::WHITE,
                ),
                Layer::solid(
                    NodeId::new("red").unwrap(),
                    Rect::new(8.0, 0.0, 8.0, 8.0),
                    Color::from_srgba8(255, 0, 0, 255),
                ),
            ],
        );
        for mode in [
            MatteMode::Alpha,
            MatteMode::Luma,
            MatteMode::AlphaInverted,
            MatteMode::LumaInverted,
        ] {
            let list = DisplayList::new(24, 8).with_layer(
                Layer::solid(
                    NodeId::new("target").unwrap(),
                    Rect::new(0.0, 0.0, 24.0, 8.0),
                    Color::from_srgba8(255, 0, 0, 255),
                )
                .with_matte(LayerMatte::new(mode, vec![matte.clone()])),
            );
            let cpu = CpuRenderer::render(&list).unwrap();
            let outcome = renderer.render_outcome(&list).unwrap();
            assert_eq!(outcome.backend, Backend::Gpu, "{:?}", outcome.warnings);
            assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
            assert_close(&outcome.frame, &cpu, 8);
            let region = Rect::new(2.0, 1.0, 14.0, 6.0);
            let region_outcome = renderer.render_region_outcome(&list, region).unwrap();
            assert_eq!(
                region_outcome.backend,
                Backend::Gpu,
                "{:?}",
                region_outcome.warnings
            );
            let pixels = crate::PixelRect::from_rect(region, 24, 8).unwrap();
            assert_eq!(
                region_outcome.frame.pixels(),
                outcome.frame.crop(pixels).unwrap().pixels()
            );
        }

        let matte_layer = Layer::solid(
            NodeId::new("shape-matte").unwrap(),
            Rect::new(4.0, 4.0, 12.0, 12.0),
            Color::from_srgba8(120, 200, 80, 200),
        )
        .with_transform(ninocut_core::Transform {
            position: ninocut_core::Vec3::new(2.0, 1.0, 0.0),
            ..ninocut_core::Transform::identity()
        })
        .with_opacity(0.8)
        .with_mask(LayerMask {
            shape: MaskShape::Rect {
                x: 0.0,
                y: 0.0,
                width: 8.0,
                height: 14.0,
                corner_radius: 0.0,
            },
            affine: Affine {
                tx: 4.0,
                ty: 2.0,
                ..Affine::IDENTITY
            },
            feather: 1.0,
            invert: false,
            opacity: 1.0,
            mode: MaskCombine::Add,
        })
        .with_effect(LayerEffect::Blur { radius: 2.0 });
        let target = Layer::rounded(
            NodeId::new("rounded").unwrap(),
            Rect::new(0.0, 0.0, 32.0, 32.0),
            Color::from_srgba8(40, 80, 220, 255),
            4.0,
        )
        .with_effect(LayerEffect::Blur { radius: 2.0 })
        .with_matte(LayerMatte::new(MatteMode::LumaInverted, vec![matte_layer]));
        let list = DisplayList::new(32, 32)
            .with_background(Color::from_srgba8(10, 20, 30, 255))
            .with_layer(target);
        let cpu = CpuRenderer::render(&list).unwrap();
        let outcome = renderer.render_outcome(&list).unwrap();
        assert_eq!(outcome.backend, Backend::Gpu, "{:?}", outcome.warnings);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        assert_close(&outcome.frame, &cpu, 8);
        let region = Rect::new(3.0, 2.0, 20.0, 18.0);
        let region_outcome = renderer.render_region_outcome(&list, region).unwrap();
        assert_eq!(region_outcome.backend, Backend::Gpu);
        let pixels = crate::PixelRect::from_rect(region, 32, 32).unwrap();
        assert_eq!(
            region_outcome.frame.pixels(),
            outcome.frame.crop(pixels).unwrap().pixels()
        );
    }
}
