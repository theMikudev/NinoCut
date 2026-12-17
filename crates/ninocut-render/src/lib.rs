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
    MaskCombine, MaskShape, Paint, PathContour, PathShape, RadialShape, RenderTarget, StrokeShape,
};
pub use frame::{Frame, PixelRect};
pub use gpu::GpuRenderer;

/// Largest blur/shadow radius, in target pixels, that the renderers apply.
///
/// Both backends quantize the radius to an integer box radius; larger values
/// are clamped to this constant deterministically. The engine reports a
/// machine-readable warning when a scene effect is clamped.
pub const MAX_BLUR_RADIUS: f32 = 128.0;

/// A machine-readable renderer warning.
///
/// The current GPU backend defers whole display lists to the CPU reference
/// when it meets unsupported content (clips, non-normal blends, effects,
/// gradient fills, or paint groups) and reports that through
/// [`Renderer::render_outcome`] with the code `gpu_cpu_fallback`.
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

/// Renderer facade. The GPU path falls back to the CPU reference for display
/// lists that use features not yet implemented on the GPU.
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
        self.render_outcome(display).map(|outcome| outcome.frame)
    }

    /// Render only the pixels inside `region`.
    ///
    /// `region` is clamped to whole target pixels with
    /// [`PixelRect::from_rect`]; the returned frame is exactly that rectangle.
    /// The CPU backend rasterizes only the requested pixels, so the result is
    /// byte-identical to cropping a full [`Self::render`] (the CPU path is the
    /// reference for partial re-render). The GPU backend has no region path:
    /// it renders the full target through the normal GPU/fallback path and
    /// crops, which is exact but not faster than a full render.
    ///
    /// Display lists containing any [`LayerEffect`] are rejected with
    /// [`RenderError::RegionUnsupported`] on the CPU backend: effects run on
    /// region-bounded offscreen buffers derived from full layer content
    /// bounds (with deterministic box-blur tail extrapolation and a
    /// target-sized fallback for nested effect groups), so content outside the
    /// requested crop can influence pixels inside it.
    pub fn render_region(
        &self,
        display: &DisplayList,
        region: ninocut_core::Rect,
    ) -> RenderResult<Frame> {
        self.render_region_outcome(display, region)
            .map(|outcome| outcome.frame)
    }

    /// Region-render with backend and warning reporting; see
    /// [`Self::render_region`].
    pub fn render_region_outcome(
        &self,
        display: &DisplayList,
        region: ninocut_core::Rect,
    ) -> RenderResult<RenderOutcome> {
        let pixels = PixelRect::from_rect(region, display.target.width, display.target.height)?;
        match (&self.backend, &self.gpu) {
            (Backend::Gpu, Some(_)) => {
                // Exactness first: the GPU has no scissor path here, so render
                // the complete target and crop the readback.
                let outcome = self.render_outcome(display)?;
                let frame = outcome.frame.crop(pixels)?;
                Ok(RenderOutcome {
                    frame,
                    warnings: outcome.warnings,
                    backend: outcome.backend,
                })
            }
            _ => Ok(RenderOutcome {
                frame: CpuRenderer::render_region(display, pixels)?,
                warnings: Vec::new(),
                backend: Backend::Cpu,
            }),
        }
    }

    /// Render and report the backend that produced the frame plus any
    /// machine-readable warnings (currently only GPU-to-CPU fallbacks).
    pub fn render_outcome(&self, display: &DisplayList) -> RenderResult<RenderOutcome> {
        match (&self.backend, &self.gpu) {
            (Backend::Gpu, Some(gpu)) => match gpu.render(display) {
                Ok(frame) => Ok(RenderOutcome {
                    frame,
                    warnings: Vec::new(),
                    backend: Backend::Gpu,
                }),
                Err(RenderError::Gpu(reason)) => {
                    let frame = CpuRenderer::render(display)?;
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
                frame: CpuRenderer::render(display)?,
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
    /// The requested region cannot be rendered exactly by this backend, for
    /// example because the display list uses layer effects whose bounded
    /// regions depend on content outside the crop. Callers that need a result
    /// must render the full target instead.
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