//! Typed errors for verification and measurement.

use std::fmt;

/// Failure produced by frame handling, metrics, checks, or report I/O.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyError {
    /// The requested image dimensions are unusable.
    InvalidImage {
        width: u32,
        height: u32,
        reason: &'static str,
    },
    /// An RGBA buffer did not match the declared dimensions.
    BufferSize { expected: usize, actual: usize },
    /// Two images intended for comparison have different dimensions.
    DimensionMismatch {
        left: (u32, u32),
        right: (u32, u32),
    },
    /// A pixel coordinate is outside the image.
    PixelOutOfBounds {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
    /// A caller supplied an argument that cannot be used.
    InvalidArgument(String),
    /// PNG decoding failed.
    Decode(String),
    /// PNG encoding failed.
    Encode(String),
    /// Filesystem access failed.
    Io { context: String, message: String },
    /// JSON serialization or parsing failed, or a schema was not accepted.
    Json(String),
}

impl VerifyError {
    /// Wrap a decoding failure.
    #[must_use]
    pub fn decode(error: impl fmt::Display) -> Self {
        Self::Decode(error.to_string())
    }

    /// Wrap an encoding failure.
    #[must_use]
    pub fn encode(error: impl fmt::Display) -> Self {
        Self::Encode(error.to_string())
    }

    /// Wrap a filesystem failure with context.
    #[must_use]
    pub fn io(context: impl Into<String>, error: impl fmt::Display) -> Self {
        Self::Io {
            context: context.into(),
            message: error.to_string(),
        }
    }

    /// Wrap a JSON serialization or parsing failure.
    #[must_use]
    pub fn json(error: impl fmt::Display) -> Self {
        Self::Json(error.to_string())
    }

    /// Construct an invalid-argument failure.
    #[must_use]
    pub fn invalid_argument(message: impl Into<String>) -> Self {
        Self::InvalidArgument(message.into())
    }
}

impl fmt::Display for VerifyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidImage {
                width,
                height,
                reason,
            } => write!(formatter, "invalid image {width}x{height}: {reason}"),
            Self::BufferSize { expected, actual } => write!(
                formatter,
                "pixel buffer has {actual} bytes but {expected} are required"
            ),
            Self::DimensionMismatch { left, right } => write!(
                formatter,
                "image dimensions differ: {}x{} and {}x{}",
                left.0, left.1, right.0, right.1
            ),
            Self::PixelOutOfBounds {
                x,
                y,
                width,
                height,
            } => write!(
                formatter,
                "pixel ({x}, {y}) is outside the {width}x{height} image"
            ),
            Self::InvalidArgument(message) => write!(formatter, "invalid argument: {message}"),
            Self::Decode(message) => write!(formatter, "PNG decode failed: {message}"),
            Self::Encode(message) => write!(formatter, "PNG encode failed: {message}"),
            Self::Io { context, message } => write!(formatter, "{context}: {message}"),
            Self::Json(message) => write!(formatter, "JSON failure: {message}"),
        }
    }
}

impl std::error::Error for VerifyError {}

#[cfg(test)]
mod tests {
    use super::VerifyError;

    #[test]
    fn errors_display_with_context() {
        let error = VerifyError::DimensionMismatch {
            left: (4, 4),
            right: (8, 8),
        };
        assert!(error.to_string().contains("dimensions differ"));
        let error = VerifyError::io("read frame", "file missing");
        assert_eq!(error.to_string(), "read frame: file missing");
    }
}