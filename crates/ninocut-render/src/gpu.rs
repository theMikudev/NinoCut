//! Headless wgpu renderer.
//!
//! The GPU path rasterizes solid colours, rounded rectangles, ellipses, inside
//! strokes, images, and affine placements in one full-screen-safe pipeline. It
//! reports [`RenderError::Gpu`] instead of drawing anything unsupported:
//! layer clips, non-normal blend modes, effects (blur/shadow), gradients, and
//! paint groups
//! make the top-level [`crate::Renderer`] fall back to the CPU reference and
//! record a machine-readable `gpu_cpu_fallback` warning through
//! [`crate::Renderer::render_outcome`]. No layer is ever silently skipped
//! because of an unsupported feature (invisible or fully transparent layers
//! are skipped by design in both backends).

use std::borrow::Cow;

use bytemuck::{Pod, Zeroable};
use ninocut_core::{BlendMode, Color};
use crate::display::Affine;
use wgpu::util::DeviceExt;

use crate::display::{DisplayList, LayerContent, StrokeShape};
use crate::{Frame, RenderError, RenderResult};

/// Uniform `shape` values understood by `shader.wgsl`.
const SHAPE_ROUNDED_BOX: u32 = 0;
const SHAPE_ELLIPSE: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct LayerUniform {
    rect: [f32; 4],
    color: [f32; 4],
    viewport: [f32; 2],
    radius: f32,
    opacity: f32,
    matrix: [f32; 4],
    translation: [f32; 2],
    shape: u32,
    stroke: f32,
}

#[derive(Debug)]
pub struct GpuRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    _white_texture: wgpu::Texture,
    white_view: wgpu::TextureView,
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
            instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                })
                .await
                .ok_or_else(|| RenderError::gpu("no suitable GPU adapter found"))?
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
            label: Some("ninocut layer bind group layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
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
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ninocut layer pipeline layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ninocut 2d pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: "vs_main",
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: "fs_main",
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8UnormSrgb,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ninocut layer sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let white_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ninocut white texture"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::ImageCopyTexture {
                texture: &white_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[255, 255, 255, 255],
            wgpu::ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let white_view = white_texture.create_view(&wgpu::TextureViewDescriptor::default());

        Ok(Self {
            device,
            queue,
            pipeline,
            bind_group_layout,
            sampler,
            _white_texture: white_texture,
            white_view,
            adapter_name: format!("{} ({:?})", info.name, info.backend),
        })
    }

    #[must_use]
    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    pub fn render(&self, display: &DisplayList) -> RenderResult<Frame> {
        let width = display.target.width;
        let height = display.target.height;
        if width == 0 || height == 0 {
            return Err(RenderError::invalid("render target must not be empty"));
        }

        // Paint groups whose opacity/blend reduce to the default can be
        // flattened into their children: with opacity 1 and normal blending,
        // sequential compositing is associative. Groups with effects, a clip,
        // opacity, or a non-normal blend need the CPU reference.
        let mut paint: Vec<&crate::display::Layer> = Vec::new();
        for layer in &display.layers {
            collect_gpu_layers(layer, &mut paint, 0).map_err(RenderError::gpu)?;
        }

        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ninocut render target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let mut textures: Vec<wgpu::Texture> = Vec::new();
        let mut views: Vec<wgpu::TextureView> = Vec::new();
        let mut drawables: Vec<(wgpu::Buffer, wgpu::BindGroup)> = Vec::new();
        let background = display.target.background;
        if background.a > 0.0 {
            drawables.push(self.make_binding(
                [0.0, 0.0, width as f32, height as f32],
                background,
                width,
                height,
                0.0,
                1.0,
                &self.white_view,
                [1.0, 0.0, 0.0, 1.0],
                [0.0, 0.0],
                SHAPE_ROUNDED_BOX,
                0.0,
            ));
        }

        for layer in paint {
            if !is_drawable(layer) {
                continue;
            }
            if let LayerContent::Stroke { width, .. } = &layer.content {
                if !width.is_finite() || *width <= 0.0 {
                    continue;
                }
            }
            let (color, radius, stroke, shape, view) = match &layer.content {
                LayerContent::Solid(color) => {
                    (*color, 0.0, 0.0, SHAPE_ROUNDED_BOX, &self.white_view)
                }
                LayerContent::RoundedRect { fill, radius } => (
                    *fill,
                    sanitize_radius(*radius),
                    0.0,
                    SHAPE_ROUNDED_BOX,
                    &self.white_view,
                ),
                LayerContent::Ellipse { fill } => {
                    (*fill, 0.0, 0.0, SHAPE_ELLIPSE, &self.white_view)
                }
                LayerContent::Stroke {
                    color,
                    width: stroke_width,
                    shape,
                } => match shape {
                    StrokeShape::RoundedRect { radius } => (
                        *color,
                        sanitize_radius(*radius),
                        *stroke_width,
                        SHAPE_ROUNDED_BOX,
                        &self.white_view,
                    ),
                    StrokeShape::Ellipse => (
                        *color,
                        0.0,
                        *stroke_width,
                        SHAPE_ELLIPSE,
                        &self.white_view,
                    ),
                },
                LayerContent::Image(frame) => {
                    let (texture, view) = self.upload_texture(frame);
                    textures.push(texture);
                    views.push(view);
                    let view = views
                        .last()
                        .ok_or_else(|| RenderError::gpu("image texture view missing"))?;
                    (Color::WHITE, 0.0, 0.0, SHAPE_ROUNDED_BOX, view)
                }
                LayerContent::Gradient(_) => {
                    return Err(RenderError::gpu(
                        "gradient fills require CPU fallback",
                    ));
                }
                LayerContent::GradientStroke { .. } => {
                    return Err(RenderError::gpu(
                        "gradient strokes require CPU fallback",
                    ));
                }
                LayerContent::PathFill { .. } | LayerContent::PathStroke { .. } => {
                    return Err(RenderError::gpu(
                        "vector path layers require CPU fallback",
                    ));
                }
                LayerContent::Group(_) => {
                    return Err(RenderError::gpu(
                        "paint groups (combined effect content) require CPU fallback",
                    ));
                }
            };
            let affine = layer
                .affine
                .unwrap_or_else(|| Affine::from_transform(layer.bounds, layer.transform));
            if !affine_is_finite(affine) {
                return Err(RenderError::gpu("non-finite layer transform requires CPU fallback"));
            }
            drawables.push(self.make_binding(
                [
                    layer.bounds.x,
                    layer.bounds.y,
                    layer.bounds.width,
                    layer.bounds.height,
                ],
                color,
                width,
                height,
                radius,
                layer.opacity,
                view,
                [affine.m11, affine.m12, affine.m21, affine.m22],
                [affine.tx, affine.ty],
                shape,
                stroke,
            ));
        }

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ninocut render encoder"),
            });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ninocut 2d pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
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
            pass.set_pipeline(&self.pipeline);
            for (_, bind_group) in &drawables {
                pass.set_bind_group(0, bind_group, &[]);
                pass.draw(0..6, 0..1);
            }
        }

        let padded_bytes_per_row = align_to(width * 4, 256);
        let output_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ninocut readback buffer"),
            size: u64::from(padded_bytes_per_row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        encoder.copy_texture_to_buffer(
            wgpu::ImageCopyTexture {
                texture: &texture,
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
            .map_err(|error| RenderError::gpu(format!("readback channel failed: {error}")))?
            .map_err(|error| RenderError::gpu(format!("readback mapping failed: {error}")))?;

        let data = slice.get_mapped_range();
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
        for row in 0..height as usize {
            let start = row * padded_bytes_per_row as usize;
            let end = start + width as usize * 4;
            pixels.extend_from_slice(&data[start..end]);
        }
        drop(data);
        output_buffer.unmap();
        drop(drawables);

        Frame::from_rgba8(width, height, pixels)
    }

    #[allow(clippy::too_many_arguments)]
    fn make_binding(
        &self,
        rect: [f32; 4],
        color: Color,
        target_width: u32,
        target_height: u32,
        radius: f32,
        opacity: f32,
        view: &wgpu::TextureView,
        matrix: [f32; 4],
        translation: [f32; 2],
        shape: u32,
        stroke: f32,
    ) -> (wgpu::Buffer, wgpu::BindGroup) {
        let uniform = LayerUniform {
            rect,
            color: color.to_array(),
            viewport: [target_width as f32, target_height as f32],
            radius,
            opacity,
            matrix,
            translation,
            shape,
            stroke,
        };
        let buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("ninocut layer uniform"),
                contents: bytemuck::bytes_of(&uniform),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ninocut layer bind group"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        (buffer, bind_group)
    }

    fn upload_texture(&self, frame: &Frame) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ninocut layer image"),
            size: wgpu::Extent3d {
                width: frame.width(),
                height: frame.height(),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.queue.write_texture(
            wgpu::ImageCopyTexture {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            frame.pixels(),
            wgpu::ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(frame.width() * 4),
                rows_per_image: Some(frame.height()),
            },
            wgpu::Extent3d {
                width: frame.width(),
                height: frame.height(),
                depth_or_array_layers: 1,
            },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        (texture, view)
    }
}

fn align_to(value: u32, alignment: u32) -> u32 {
    value.div_ceil(alignment) * alignment
}

/// Maximum paint-group nesting the GPU flattener accepts before deferring to
/// the CPU reference.
const MAX_GPU_GROUP_DEPTH: usize = 8;

fn collect_gpu_layers<'a>(
    layer: &'a crate::display::Layer,
    output: &mut Vec<&'a crate::display::Layer>,
    depth: usize,
) -> Result<(), String> {
    if !layer.visible || !layer.opacity.is_finite() || layer.opacity <= 0.0 {
        return Ok(());
    }
    if depth > MAX_GPU_GROUP_DEPTH {
        return Err(
            "paint groups are nested too deeply for the GPU backend; CPU fallback".to_string(),
        );
    }
    if layer.clip.is_some() {
        return Err("layer clip requires CPU fallback".to_string());
    }
    if layer.blend != BlendMode::Normal {
        return Err("non-normal blend requires CPU fallback".to_string());
    }
    if !layer.effects.is_empty() {
        return Err(
            "layer effects (blur/shadow/glow/color adjust) require CPU fallback".to_string(),
        );
    }
    if !layer.masks.is_empty() {
        return Err("layer masks require CPU fallback".to_string());
    }
    match &layer.content {
        LayerContent::Group(children) => {
            if (layer.opacity - 1.0).abs() > 1.0e-4 {
                return Err("group opacity requires CPU fallback".to_string());
            }
            for child in children {
                collect_gpu_layers(child, output, depth + 1)?;
            }
            Ok(())
        }
        _ => {
            output.push(layer);
            Ok(())
        }
    }
}

fn sanitize_radius(radius: f32) -> f32 {
    if radius.is_finite() {
        radius.max(0.0)
    } else {
        0.0
    }
}

fn is_drawable(layer: &crate::display::Layer) -> bool {
    let bounds = layer.bounds;
    bounds.x.is_finite()
        && bounds.y.is_finite()
        && bounds.width.is_finite()
        && bounds.height.is_finite()
        && bounds.width > 0.0
        && bounds.height > 0.0
}

fn affine_is_finite(affine: Affine) -> bool {
    affine.m11.is_finite()
        && affine.m12.is_finite()
        && affine.m21.is_finite()
        && affine.m22.is_finite()
        && affine.tx.is_finite()
        && affine.ty.is_finite()
}

#[cfg(test)]
mod tests {
    use ninocut_core::{Color, NodeId, Rect};

    use super::{GpuRenderer, LayerUniform};
    use crate::display::{DisplayList, Layer, LayerEffect};
    use crate::{Backend, CpuRenderer, Frame, Renderer};

    #[test]
    fn gpu_renders_a_solid_rectangle_when_available() {
        let renderer = match GpuRenderer::new() {
            Ok(renderer) => renderer,
            Err(error) => {
                eprintln!("GPU unavailable, skipping GPU test: {error}");
                return;
            }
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
        let renderer = match GpuRenderer::new() {
            Ok(renderer) => renderer,
            Err(error) => {
                eprintln!("GPU unavailable, skipping GPU test: {error}");
                return;
            }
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
        let renderer = match GpuRenderer::new() {
            Ok(renderer) => renderer,
            Err(error) => {
                eprintln!("GPU unavailable, skipping GPU test: {error}");
                return;
            }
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
        let renderer = match GpuRenderer::new() {
            Ok(renderer) => renderer,
            Err(error) => {
                eprintln!("GPU unavailable, skipping GPU test: {error}");
                return;
            }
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
    fn gpu_falls_back_to_the_cpu_reference_for_gradients() {
        let renderer = match Renderer::new(Backend::Gpu) {
            Ok(renderer) => renderer,
            Err(error) => {
                eprintln!("GPU unavailable, skipping GPU test: {error}");
                return;
            }
        };
        let gradient = crate::display::Gradient::new(
            crate::display::GradientGeometry::Linear { angle_deg: 90.0 },
            vec![
                crate::display::GradientStop {
                    color: Color::from_srgba8(255, 0, 0, 255),
                    position: Some(0.0),
                },
                crate::display::GradientStop {
                    color: Color::from_srgba8(0, 0, 255, 255),
                    position: Some(1.0),
                },
            ],
        );
        let list = DisplayList::new(32, 32).with_layer(Layer::gradient(
            NodeId::new("gradient").unwrap(),
            Rect::new(4.0, 4.0, 24.0, 24.0),
            gradient,
        ));
        let outcome = renderer.render_outcome(&list).unwrap();
        assert_eq!(outcome.backend, Backend::Cpu);
        assert!(
            outcome
                .warnings
                .iter()
                .any(|warning| warning.code == "gpu_cpu_fallback"
                    && warning.message.contains("gradient")),
            "expected a gradient fallback warning: {:?}",
            outcome.warnings
        );
        let reference = CpuRenderer::render(&list).unwrap();
        assert_eq!(outcome.frame.content_hash(), reference.content_hash());
        // The fallback still paints the gradient instead of drawing nothing.
        let left = outcome.frame.pixel(6, 16).unwrap();
        let right = outcome.frame.pixel(26, 16).unwrap();
        assert!(left[0] > 200, "left was {left:?}");
        assert!(right[2] > 200, "right was {right:?}");
    }
    #[test]
    fn uniform_matches_the_wgsl_layout() {
        assert_eq!(std::mem::size_of::<LayerUniform>(), 80);
    }

    #[test]
    fn gpu_renders_ellipses_and_inside_strokes() {
        let renderer = match GpuRenderer::new() {
            Ok(renderer) => renderer,
            Err(error) => {
                eprintln!("GPU unavailable, skipping GPU test: {error}");
                return;
            }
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
        // The blue stroke band sits one pixel inside the left edge at the
        // vertical center; the centre of the ring stays unfilled.
        assert!(frame.pixel(9, 16).unwrap()[2] > 100);
    }

    #[test]
    fn gpu_reports_no_warning_for_supported_content() {
        let renderer = match Renderer::new(Backend::Gpu) {
            Ok(renderer) => renderer,
            Err(error) => {
                eprintln!("GPU unavailable, skipping GPU test: {error}");
                return;
            }
        };
        // A fill + stroke paint group with default opacity/blend is flattened
        // by the GPU backend instead of forcing a CPU fallback.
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

    #[test]
    fn gpu_falls_back_to_the_cpu_reference_with_a_warning_for_effects() {
        let renderer = match Renderer::new(Backend::Gpu) {
            Ok(renderer) => renderer,
            Err(error) => {
                eprintln!("GPU unavailable, skipping GPU test: {error}");
                return;
            }
        };
        let list = DisplayList::new(32, 32).with_layer(
            Layer::ellipse(
                NodeId::new("blurred").unwrap(),
                Rect::new(8.0, 8.0, 16.0, 16.0),
                Color::from_srgba8(255, 255, 255, 255),
            )
            .with_effect(LayerEffect::Blur { radius: 4.0 }),
        );
        let outcome = renderer.render_outcome(&list).unwrap();
        assert_eq!(outcome.backend, Backend::Cpu);
        assert!(
            outcome
                .warnings
                .iter()
                .any(|warning| warning.code == "gpu_cpu_fallback"),
            "expected a machine-readable fallback warning: {:?}",
            outcome.warnings
        );
        let reference = CpuRenderer::render(&list).unwrap();
        assert_eq!(outcome.frame.content_hash(), reference.content_hash());
    }
}