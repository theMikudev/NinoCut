//! Typed errors for text shaping and rendering.

use std::fmt;
use std::io;

use ninocut_core::ErrorCode;

/// Result type used throughout the text crate.
pub type TextResult<T> = Result<T, TextError>;

/// A failure while loading fonts, validating a style, laying out text, or
/// rasterizing glyphs into a frame.
///
/// The variants carry enough context to be reported in a CLI error envelope;
/// [`TextError::code`] maps them onto the shared [`ErrorCode`] classes.
#[derive(Debug)]
pub enum TextError {
    /// A [`crate::TextStyle`] field is missing, non-finite, or out of range.
    InvalidStyle {
        /// The style field that failed validation, such as `size`.
        field: &'static str,
        /// What is wrong with the value.
        message: String,
    },
    /// The output frame dimensions are zero, too large, or otherwise invalid.
    InvalidCanvas {
        width: u32,
        height: u32,
        message: String,
    },
    /// Font bytes could not be parsed, or no OpenType face was found.
    InvalidFont {
        /// Human-readable font label, usually the file path or asset name.
        source: String,
        message: String,
    },
    /// A font file or directory could not be read.
    Io {
        /// What was being read.
        context: String,
        source: io::Error,
    },
    /// Shaping or rasterization failed for an otherwise valid request.
    Layout {
        message: String,
    },
}

impl TextError {
    pub(crate) fn invalid_style(field: &'static str, message: impl Into<String>) -> Self {
        Self::InvalidStyle {
            field,
            message: message.into(),
        }
    }

    pub(crate) fn invalid_canvas(width: u32, height: u32, message: impl Into<String>) -> Self {
        Self::InvalidCanvas {
            width,
            height,
            message: message.into(),
        }
    }

    pub(crate) fn invalid_font(source: impl Into<String>, message: impl Into<String>) -> Self {
        Self::InvalidFont {
            source: source.into(),
            message: message.into(),
        }
    }

    pub(crate) fn io(context: impl Into<String>, source: io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }

    pub(crate) fn layout(message: impl Into<String>) -> Self {
        Self::Layout {
            message: message.into(),
        }
    }

    /// The shared NinoCut error class for this failure.
    #[must_use]
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::InvalidStyle { .. } | Self::InvalidCanvas { .. } | Self::InvalidFont { .. } => {
                ErrorCode::InvalidArgument
            }
            Self::Io { .. } => ErrorCode::Io,
            Self::Layout { .. } => ErrorCode::Internal,
        }
    }
}

impl fmt::Display for TextError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidStyle { field, message } => {
                write!(formatter, "invalid text style field `{field}`: {message}")
            }
            Self::InvalidCanvas {
                width,
                height,
                message,
            } => write!(formatter, "invalid text canvas {width}x{height}: {message}"),
            Self::InvalidFont { source, message } => {
                write!(formatter, "invalid font `{source}`: {message}")
            }
            Self::Io { context, source } => {
                write!(formatter, "I/O error while {context}: {source}")
            }
            Self::Layout { message } => write!(formatter, "text layout failed: {message}"),
        }
    }
}

impl std::error::Error for TextError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}