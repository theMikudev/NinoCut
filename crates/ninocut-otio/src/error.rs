//! Typed errors for OpenTimelineIO import and export.

use std::fmt;

/// Failure produced while reading, validating, mapping, or writing OTIO data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OtioError {
    /// The document is not valid JSON or does not match the expected shape.
    Json(String),
    /// An `OTIO_SCHEMA` string is missing or malformed.
    Schema { path: String, message: String },
    /// A schema kind or version is not supported.
    UnsupportedSchema { path: String, schema: String },
    /// A field contains a value that violates the OTIO contract.
    InvalidValue { path: String, message: String },
    /// A time value is not finite, has a non-positive rate, or overflows.
    InvalidTime { path: String, message: String },
    /// A media reference cannot be resolved under the active policy.
    Media { path: String, message: String },
    /// Filesystem access failed.
    Io { path: String, message: String },
}

impl OtioError {
    /// Wrap a JSON parsing or serialization failure.
    #[must_use]
    pub fn json(error: impl fmt::Display) -> Self {
        Self::Json(error.to_string())
    }

    /// Construct a schema-shape failure.
    #[must_use]
    pub fn schema(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Schema {
            path: path.into(),
            message: message.into(),
        }
    }

    /// Construct an unsupported-schema failure.
    #[must_use]
    pub fn unsupported(path: impl Into<String>, schema: impl Into<String>) -> Self {
        Self::UnsupportedSchema {
            path: path.into(),
            schema: schema.into(),
        }
    }

    /// Construct an invalid-value failure.
    #[must_use]
    pub fn value(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self::InvalidValue {
            path: path.into(),
            message: message.into(),
        }
    }

    /// Construct an invalid-time failure.
    #[must_use]
    pub fn time(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self::InvalidTime {
            path: path.into(),
            message: message.into(),
        }
    }

    /// Construct a media-reference failure.
    #[must_use]
    pub fn media(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Media {
            path: path.into(),
            message: message.into(),
        }
    }

    /// Construct a filesystem failure.
    #[must_use]
    pub fn io(path: impl Into<String>, error: impl fmt::Display) -> Self {
        Self::Io {
            path: path.into(),
            message: error.to_string(),
        }
    }
}

impl fmt::Display for OtioError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(message) => write!(formatter, "OTIO JSON failure: {message}"),
            Self::Schema { path, message } => {
                write!(formatter, "OTIO schema failure at {path}: {message}")
            }
            Self::UnsupportedSchema { path, schema } => {
                write!(formatter, "unsupported OTIO schema `{schema}` at {path}")
            }
            Self::InvalidValue { path, message } => {
                write!(formatter, "invalid OTIO value at {path}: {message}")
            }
            Self::InvalidTime { path, message } => {
                write!(formatter, "invalid OTIO time at {path}: {message}")
            }
            Self::Media { path, message } => {
                write!(formatter, "media reference failure at {path}: {message}")
            }
            Self::Io { path, message } => write!(formatter, "{path}: {message}"),
        }
    }
}

impl std::error::Error for OtioError {}

#[cfg(test)]
mod tests {
    use super::OtioError;

    #[test]
    fn errors_describe_their_path() {
        let error = OtioError::schema("timeline.tracks", "expected Stack.1");
        assert!(error.to_string().contains("timeline.tracks"));
        let error = OtioError::time("clip.source_range", "rate must be positive");
        assert!(error.to_string().contains("rate must be positive"));
    }
}