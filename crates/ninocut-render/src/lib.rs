//! Headless rendering for NinoCut.
//!
//! The display list is backend independent. The CPU renderer is the reference
//! implementation and works everywhere; the GPU renderer uses `wgpu` with an
//! offscreen target and no window.

use std::fmt;
use std::io;

pub mod cpu;
pub mod display;
pub mod frame;
pub mod gpu;

pub use cpu::CpuRenderer;
pub use display::{
    resolve_gradient_stops, sample_gradient_stops, DisplayList, FillRule, Gradient,
    GradientGeometry, GradientShape, GradientStop, Layer, LayerContent, LayerEffect, LayerMask,
    LayerPluginEffect, MaskCombine, MaskShape, Paint, PathContour, PathShape, RadialShape,
    RenderTarget, StrokeShape,
};
pub use frame::{Frame, PixelRect};
pub use gpu::GpuRenderer;

/// Largest blur/shadow radius, in target pixels, that the renderers apply.
///
/// Both backends quantize the radius to an integer box radius; larger values
/// are clamped to this constant deterministically. The engine reports a
/// machine-readable warning when a scene effect is clamped.
pub const MAX_BLUR_RADIUS: f32 = 128.0;

/// Blur kernel reach in target pixels for a blur, shadow, or glow radius.
///
/// Both backends quantize the radius to an integer box radius using
/// `sigma = radius / 2` and `round((sqrt(1 + 4 * sigma^2) - 1) / 2)`,
/// clamped to 64, then run three separable box passes. The combined reach is
/// therefore `3 * box_radius` target pixels on every side. This helper exposes
/// that exact reach so dirty-rectangle callers can expand bounds without
/// duplicating the kernel formula.
#[must_use]
pub fn blur_reach_pixels(radius: f32) -> u32 {
    if radius.is_nan() {
        return 0;
    }
    let radius = radius.clamp(0.0, MAX_BLUR_RADIUS);
    if radius <= 0.0 {
        return 0;
    }
    let sigma = radius * 0.5;
    let quantized = (((1.0 + 4.0 * sigma * sigma).sqrt() - 1.0) * 0.5).round();
    let box_radius = if quantized < 1.0 {
        1
    } else {
        (quantized as u32).min(64)
    };
    box_radius.saturating_mul(3)
}

/// Largest per-effect padding reach, in target pixels, honored by the
/// renderer's bounded plugin effect regions.
pub const MAX_PLUGIN_EFFECT_PADDING: f32 = 1024.0;

/// Integer target-pixel reach for a plugin effect padding value.
///
/// Non-finite and non-positive values contribute no reach; larger values are
/// clamped to MAX_PLUGIN_EFFECT_PADDING and rounded up to whole pixels so
/// fractional reach is never truncated.
#[must_use]
pub fn plugin_effect_padding_pixels(padding: f32) -> u32 {
    if !padding.is_finite() || padding <= 0.0 {
        0
    } else {
        padding.min(MAX_PLUGIN_EFFECT_PADDING).ceil() as u32
    }
}

/// Identity of one node plugin-effect invocation on the CPU reference path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginEffectContext {
    pub node: ninocut_core::NodeId,
    pub effect_index: usize,
    pub frame_index: u64,
}

/// Host callback that executes per-node WASM effect plugins on the CPU
/// reference path.
///
/// The host receives a sRGB premultiplied RGBA8 frame covering the layer's
/// bounded scratch region and must return a frame with identical dimensions.
/// Implementations may keep interior state across sequential calls (for
/// example stateful guest instances), so apply takes &self.
pub trait PluginEffectHost {
    fn apply(
        &self,
        effect: &LayerPluginEffect,
        context: &PluginEffectContext,
        frame: &Frame,
    ) -> RenderResult<Frame>;
}

/// Quantize a shadow offset to whole target pixels.
///
/// Non-finite values become `0`; finite values use `f32::round` (half away
/// from zero) and are clamped to the deterministic limit of +/-1,000,000
/// pixels used by the effects implementation.
#[must_use]
pub fn quantize_shadow_offset(value: f32) -> i32 {
    if !value.is_finite() {
        return 0;
    }
    value.round().clamp(-1_000_000.0, 1_000_000.0) as i32
}

/// A machine-readable renderer warning.
///
/// The GPU backend renders the full 2D feature set (solid shapes, gradients,
/// images, paths, masks, effects, non-normal blends, clips, and paint groups)
/// without deferring normal display lists. It reports `gpu_cpu_fallback`
/// through [`Renderer::render_outcome`] only when it returns an explicit
/// [`RenderError::Gpu`] (for example a GPU texture-size/data-limit exceeded
/// or a device/driver validation failure), never by silently skipping layers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderWarning {
    pub code: String,
    pub message: String,
}

impl RenderWarning {
    #[must_use]
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

/// A rendered frame plus what actually happened while producing it.
#[derive(Debug, Clone)]
pub struct RenderOutcome {
    pub frame: Frame,
    pub warnings: Vec<RenderWarning>,
    /// The backend that produced `frame` (the CPU reference after a fallback).
    pub backend: Backend,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Backend {
    #[default]
    Cpu,
    Gpu,
}

/// Renderer facade. The GPU path renders the complete 2D display-list feature
/// set and falls back to the CPU reference only when the GPU backend returns
/// an explicit [`RenderError::Gpu`] (data/texture limit or device validation
/// failure), reporting a `gpu_cpu_fallback` warning.
pub struct Renderer {
    backend: Backend,
    gpu: Option<GpuRenderer>,
}

impl Renderer {
    pub fn new(backend: Backend) -> RenderResult<Self> {
        let gpu = match backend {
            Backend::Cpu => None,
            Backend::Gpu => Some(GpuRenderer::new()?),
        };
        Ok(Self { backend, gpu })
    }

    pub fn auto() -> RenderResult<Self> {
        match GpuRenderer::new() {
            Ok(gpu) => Ok(Self {
                backend: Backend::Gpu,
                gpu: Some(gpu),
            }),
            Err(_) => Ok(Self {
                backend: Backend::Cpu,
                gpu: None,
            }),
        }
    }

    #[must_use]
    pub const fn backend(&self) -> Backend {
        self.backend
    }

    #[must_use]
    pub fn adapter_name(&self) -> Option<&str> {
        self.gpu.as_ref().map(GpuRenderer::adapter_name)
    }

    pub fn render(&self, display: &DisplayList) -> RenderResult<Frame> {
        self.render_with_plugins(display, None)
    }

    /// Render with an optional CPU plugin host for layers carrying
    /// plugin_effects. Passing None is an error when any layer has plugin
    /// effects (they are never silently skipped).
    pub fn render_with_plugins(
        &self,
        display: &DisplayList,
        plugins: Option<&dyn PluginEffectHost>,
    ) -> RenderResult<Frame> {
        self.render_outcome_with_plugins(display, plugins)
            .map(|outcome| outcome.frame)
    }

    /// Render only the pixels inside `region`.
    ///
    /// `region` is clamped to whole target pixels with
    /// [`PixelRect::from_rect`]; the returned frame is exactly that rectangle.
    /// The CPU backend rasterizes only the requested pixels (including masks,
    /// clips, groups, and effects whose bounded scratch regions are derived
    /// from full display-list bounds), so the result is byte-identical to
    /// cropping a full [`Self::render`]. The GPU backend renders into
    /// region-sized canvas/final textures and reads back only the region, so
    /// normal dirty-region renders avoid full-frame work while matching a full
    /// GPU render crop exactly on a fixed adapter/driver. Bounded effects keep
    /// their content-plus-reach scratch regions; nested effect groups whose
    /// scratch cannot be bounded still use a full-target intermediate and then
    /// composite the requested region. All 2D display-list features are
    /// supported on both region paths without a fallback warning.
    pub fn render_region(
        &self,
        display: &DisplayList,
        region: ninocut_core::Rect,
    ) -> RenderResult<Frame> {
        self.render_region_with_plugins(display, region, None)
    }

    /// Region-render with an optional CPU plugin host; see
    /// render_with_plugins.
    pub fn render_region_with_plugins(
        &self,
        display: &DisplayList,
        region: ninocut_core::Rect,
        plugins: Option<&dyn PluginEffectHost>,
    ) -> RenderResult<Frame> {
        self.render_region_outcome_with_plugins(display, region, plugins)
            .map(|outcome| outcome.frame)
    }

    /// Region-render with backend and warning reporting; see
    /// render_region.
    pub fn render_region_outcome(
        &self,
        display: &DisplayList,
        region: ninocut_core::Rect,
    ) -> RenderResult<RenderOutcome> {
        self.render_region_outcome_with_plugins(display, region, None)
    }

    /// Region-render with backend/warning reporting and an optional CPU plugin
    /// host.
    pub fn render_region_outcome_with_plugins(
        &self,
        display: &DisplayList,
        region: ninocut_core::Rect,
        plugins: Option<&dyn PluginEffectHost>,
    ) -> RenderResult<RenderOutcome> {
        let pixels = PixelRect::from_rect(region, display.target.width, display.target.height)?;
        match (&self.backend, &self.gpu) {
            (Backend::Gpu, Some(gpu)) => match gpu.render_region(display, pixels) {
                Ok(frame) => Ok(RenderOutcome {
                    frame,
                    warnings: Vec::new(),
                    backend: Backend::Gpu,
                }),
                Err(RenderError::Gpu(reason)) => {
                    let frame = CpuRenderer::render_region_with_plugins(display, pixels, plugins)?;
                    Ok(RenderOutcome {
                        frame,
                        warnings: vec![RenderWarning::new(
                            "gpu_cpu_fallback",
                            format!(
                                "GPU backend deferred this display list to the CPU reference: {reason}"
                            ),
                        )],
                        backend: Backend::Cpu,
                    })
                }
                Err(error) => Err(error),
            },
            _ => Ok(RenderOutcome {
                frame: CpuRenderer::render_region_with_plugins(display, pixels, plugins)?,
                warnings: Vec::new(),
                backend: Backend::Cpu,
            }),
        }
    }

    /// Render and report the backend that produced the frame plus any
    /// machine-readable warnings (currently GPU-to-CPU fallbacks when the GPU
    /// backend returns an explicit RenderError::Gpu).
    pub fn render_outcome(&self, display: &DisplayList) -> RenderResult<RenderOutcome> {
        self.render_outcome_with_plugins(display, None)
    }

    /// Render with backend/warning reporting and an optional CPU plugin host.
    ///
    /// GPU rendering returns RenderError::Gpu("plugin effects require CPU")
    /// when any layer carries plugin effects, which triggers the normal
    /// GPU-to-CPU fallback and gpu_cpu_fallback warning; the CPU reference
    /// then runs the plugin host. Without a host the CPU path returns
    /// RenderError::Invalid instead of skipping plugin effects.
    pub fn render_outcome_with_plugins(
        &self,
        display: &DisplayList,
        plugins: Option<&dyn PluginEffectHost>,
    ) -> RenderResult<RenderOutcome> {
        match (&self.backend, &self.gpu) {
            (Backend::Gpu, Some(gpu)) => match gpu.render(display) {
                Ok(frame) => Ok(RenderOutcome {
                    frame,
                    warnings: Vec::new(),
                    backend: Backend::Gpu,
                }),
                Err(RenderError::Gpu(reason)) => {
                    let frame = CpuRenderer::render_with_plugins(display, plugins)?;
                    Ok(RenderOutcome {
                        frame,
                        warnings: vec![RenderWarning::new(
                            "gpu_cpu_fallback",
                            format!(
                                "GPU backend deferred this display list to the CPU reference: {reason}"
                            ),
                        )],
                        backend: Backend::Cpu,
                    })
                }
                Err(error) => Err(error),
            },
            _ => Ok(RenderOutcome {
                frame: CpuRenderer::render_with_plugins(display, plugins)?,
                warnings: Vec::new(),
                backend: Backend::Cpu,
            }),
        }
    }
}

pub type RenderResult<T> = Result<T, RenderError>;

#[derive(Debug)]
pub enum RenderError {
    Invalid(String),
    Io(io::Error),
    Png(String),
    Gpu(String),
    /// The requested region cannot be rendered exactly by this backend.
    /// Callers that need a result must render the full target instead. The CPU
    /// reference region rasterizer now supports effects, masks, clips, and
    /// groups, so this variant is reserved for backends or future inputs that
    /// genuinely cannot produce an exact crop.
    RegionUnsupported(String),
}

impl RenderError {
    #[must_use]
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }

    #[must_use]
    pub fn png(message: impl Into<String>) -> Self {
        Self::Png(message.into())
    }

    #[must_use]
    pub fn gpu(message: impl Into<String>) -> Self {
        Self::Gpu(message.into())
    }

    #[must_use]
    pub fn region_unsupported(message: impl Into<String>) -> Self {
        Self::RegionUnsupported(message.into())
    }
}

impl fmt::Display for RenderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => formatter.write_str(message),
            Self::Io(error) => write!(formatter, "I/O error: {error}"),
            Self::Png(message) => write!(formatter, "PNG error: {message}"),
            Self::Gpu(message) => write!(formatter, "GPU error: {message}"),
            Self::RegionUnsupported(message) => {
                write!(formatter, "region unsupported: {message}")
            }
        }
    }
}

impl std::error::Error for RenderError {}

impl From<io::Error> for RenderError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}