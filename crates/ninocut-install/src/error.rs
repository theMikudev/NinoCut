//! Typed errors for installation and uninstall operations.

use std::fmt;
use std::io;

use ninocut_core::ErrorCode;

/// Failure raised by the installer, registry, process, or uninstall paths.
#[derive(Debug)]
pub enum InstallError {
    /// A path is malformed, relative, or otherwise unusable.
    InvalidPath { path: String, reason: String },
    /// A filesystem root or another unscoped location was refused.
    UnsupportedLocation { path: String },
    /// An existing directory contains unrelated files.
    UnrelatedDirectory { path: String },
    /// A path escaped its managed root or used ambiguous separators.
    Traversal { path: String },
    /// The installation manifest is invalid or inconsistent.
    Manifest { path: String, reason: String },
    /// JSON could not be read or written.
    Json {
        path: String,
        source: serde_json::Error,
    },
    /// Filesystem access failed.
    Io { context: String, source: io::Error },
    /// A required file or installation was not found.
    NotFound { what: String },
    /// The installation is in the wrong state for the request.
    InvalidState { message: String },
    /// Process enumeration or termination failed.
    Process { message: String },
    /// User PATH registry access failed.
    Registry { message: String },
}

impl InstallError {
    /// Construct an I/O error with a stable context string.
    pub fn io(context: impl Into<String>, source: io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }

    /// Construct an invalid-path error.
    pub fn invalid_path(path: impl Into<String>, reason: impl Into<String>) -> Self {
        Self::InvalidPath {
            path: path.into(),
            reason: reason.into(),
        }
    }

    /// Construct a manifest error.
    pub fn manifest(path: impl Into<String>, reason: impl Into<String>) -> Self {
        Self::Manifest {
            path: path.into(),
            reason: reason.into(),
        }
    }

    /// Stable error class reported by the CLI.
    #[must_use]
    pub const fn code(&self) -> ErrorCode {
        match self {
            Self::InvalidPath { .. }
            | Self::UnsupportedLocation { .. }
            | Self::UnrelatedDirectory { .. }
            | Self::Traversal { .. } => ErrorCode::InvalidArgument,
            Self::Manifest { .. } | Self::InvalidState { .. } => ErrorCode::InvalidState,
            Self::Json { .. } => ErrorCode::InvalidState,
            Self::NotFound { .. } => ErrorCode::NotFound,
            Self::Io { .. } | Self::Process { .. } | Self::Registry { .. } => ErrorCode::Io,
        }
    }
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath { path, reason } => {
                write!(f, "invalid path {path:?}: {reason}")
            }
            Self::UnsupportedLocation { path } => {
                write!(f, "refusing to install into unscoped location {path:?}")
            }
            Self::UnrelatedDirectory { path } => write!(
                f,
                "refusing to install into {path:?}: the directory is not empty and is not a NinoCut installation"
            ),
            Self::Traversal { path } => {
                write!(f, "managed path {path:?} escapes the installation root")
            }
            Self::Manifest { path, reason } => {
                write!(f, "invalid installation manifest {path:?}: {reason}")
            }
            Self::Json { path, source } => {
                write!(f, "failed to parse JSON at {path:?}: {source}")
            }
            Self::Io { context, source } => write!(f, "{context}: {source}"),
            Self::NotFound { what } => write!(f, "{what} was not found"),
            Self::InvalidState { message } => f.write_str(message),
            Self::Process { message } => write!(f, "process operation failed: {message}"),
            Self::Registry { message } => write!(f, "registry operation failed: {message}"),
        }
    }
}

impl std::error::Error for InstallError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Json { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl From<serde_json::Error> for InstallError {
    fn from(source: serde_json::Error) -> Self {
        Self::Json {
            path: "<memory>".to_owned(),
            source,
        }
    }
}
