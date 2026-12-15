//! Typed failures raised by the 3D renderers.

use std::fmt;

use serde::Serialize;

/// Stable failure class for every error raised while preparing or rendering a
/// 3D scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RenderErrorCode {
    /// The camera contains non-finite values, a degenerate basis, or an
    /// unusable projection.
    InvalidCamera,
    /// The requested frame size is zero or overflows the address space.
    InvalidDimensions,
    /// A scene table reference is out of range or the selected scene is empty.
    InvalidScene,
    /// The node hierarchy contains a cycle or a missing link.
    InvalidHierarchy,
    /// Skin joints, weights, or inverse bind matrices are unusable.
    InvalidSkin,
    /// A material reference is out of range.
    InvalidMaterial,
    /// The image container is not a format this renderer decodes.
    UnsupportedImageFormat,
    /// The encoded image bytes could not be decoded.
    ImageDecode,
    /// The frame buffer could not be constructed.
    FrameBuffer,
    /// The requested animation could not be evaluated.
    InvalidAnimation,
    /// No usable GPU adapter is available, or GPU use was explicitly disabled.
    GpuUnavailable,
    /// An adapter was found but the logical device could not be created.
    GpuDevice,
    /// GPU pipeline creation, submission, or readback failed.
    GpuRender,
}

impl RenderErrorCode {
    /// Machine-readable name used in reports and logs.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidCamera => "invalid_camera",
            Self::InvalidDimensions => "invalid_dimensions",
            Self::InvalidScene => "invalid_scene",
            Self::InvalidHierarchy => "invalid_hierarchy",
            Self::InvalidSkin => "invalid_skin",
            Self::InvalidMaterial => "invalid_material",
            Self::UnsupportedImageFormat => "unsupported_image_format",
            Self::ImageDecode => "image_decode",
            Self::FrameBuffer => "frame_buffer",
            Self::InvalidAnimation => "invalid_animation",
            Self::GpuUnavailable => "gpu_unavailable",
            Self::GpuDevice => "gpu_device",
            Self::GpuRender => "gpu_render",
        }
    }
}

/// A typed, machine-readable rendering failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RenderError {
    /// Stable failure class.
    pub code: RenderErrorCode,
    /// Human-readable explanation with the affected values.
    pub message: String,
}

impl RenderError {
    #[must_use]
    pub fn new(code: RenderErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// Stable error class.
    #[must_use]
    pub const fn code(&self) -> RenderErrorCode {
        self.code
    }
}

impl fmt::Display for RenderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for RenderError {}

impl From<ninocut_render::RenderError> for RenderError {
    fn from(error: ninocut_render::RenderError) -> Self {
        Self::new(RenderErrorCode::FrameBuffer, error.to_string())
    }
}