//! Typed errors for the HTML/CSS compiler.
//!
//! Malformed markup and CSS are recovered and reported through
//! [`Diagnostics`](crate::Diagnostics); they are not fatal. Fatal errors are
//! limited to invalid compiler options and breached resource limits.

use std::fmt;

/// Fatal error raised before or while compiling a document.
#[derive(Debug, Clone, PartialEq)]
pub enum CompileError {
    /// The viewport width or height is not a positive, finite pixel value.
    InvalidViewport {
        /// Requested viewport width in pixels.
        width: f32,
        /// Requested viewport height in pixels.
        height: f32,
    },
    /// The root font size is not a positive, finite pixel value within the
    /// supported maximum.
    InvalidRootFontSize {
        /// Requested root font size in pixels.
        size: f32,
    },
    /// An option outside its valid range.
    InvalidOption {
        /// Option name.
        name: &'static str,
        /// Explanation.
        message: String,
    },
    /// A forced interaction state named an element id that does not exist
    /// in the document.
    UnknownElementId {
        /// Element id from the forced-state map.
        element: String,
    },
    /// A compile-time resource limit was exceeded.
    ResourceLimit {
        /// Name of the limit, e.g. `elements`.
        resource: &'static str,
        /// Configured maximum.
        limit: usize,
        /// Observed value.
        actual: usize,
    },
    /// The underlying HTML parser reported an I/O failure.
    ///
    /// This cannot happen for in-memory strings in normal operation and is
    /// surfaced instead of being swallowed.
    HtmlParse {
        /// Parser error message.
        message: String,
    },
}

impl fmt::Display for CompileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidViewport { width, height } => write!(
                formatter,
                "viewport must be finite and larger than zero, got {width}x{height}"
            ),
            Self::InvalidRootFontSize { size } => write!(
                formatter,
                "root font size must be finite, larger than zero, and at most {}px, got {size}",
                crate::css::values::MAX_FONT_SIZE
            ),
            Self::InvalidOption { name, message } => {
                write!(formatter, "invalid option {name}: {message}")
            }
            Self::UnknownElementId { element } => write!(
                formatter,
                "forced interaction state names unknown element id `{element}`"
            ),
            Self::ResourceLimit {
                resource,
                limit,
                actual,
            } => write!(
                formatter,
                "resource limit exceeded: {resource} is {actual}, limit is {limit}"
            ),
            Self::HtmlParse { message } => write!(formatter, "HTML parse failed: {message}"),
        }
    }
}

impl std::error::Error for CompileError {}

/// Whether a value is malformed or merely outside the supported subset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueErrorKind {
    /// The value is syntactically or semantically invalid.
    Invalid,
    /// The value is valid CSS but not supported by this compiler.
    Unsupported,
}

/// Error emitted while parsing a single CSS declaration value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueError {
    /// Property the value belongs to, e.g. `width`.
    pub property: String,
    /// Human-readable reason.
    pub message: String,
    /// Invalid versus unsupported.
    pub kind: ValueErrorKind,
}

impl ValueError {
    pub(crate) fn invalid(property: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            property: property.into(),
            message: message.into(),
            kind: ValueErrorKind::Invalid,
        }
    }

    pub(crate) fn unsupported(property: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            property: property.into(),
            message: message.into(),
            kind: ValueErrorKind::Unsupported,
        }
    }
}

impl fmt::Display for ValueError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "invalid value for {}: {}", self.property, self.message)
    }
}

impl std::error::Error for ValueError {}
