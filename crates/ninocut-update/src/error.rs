//! Typed errors for update planning, staging, and application.

use std::fmt;
use std::io;

use ninocut_core::ErrorCode;
use ninocut_install::InstallError;

/// Failure raised while planning or applying an update.
#[derive(Debug)]
pub enum UpdateError {
    /// Installation-layer failure.
    Install(InstallError),
    /// The update request or staged payload is invalid.
    InvalidUpdate { message: String },
    /// The parent engine process did not exit before the timeout.
    ParentStillRunning { pid: u32 },
    /// The staged engine failed its health check.
    HealthCheck { message: String },
    /// The engine could not be relaunched.
    EngineStart { message: String },
    /// Rollback could not restore the previous installation.
    RollbackFailed { message: String },
    /// Required state is missing.
    NotFound { what: String },
    /// JSON could not be read or written.
    Json {
        path: String,
        source: serde_json::Error,
    },
    /// Filesystem access failed.
    Io { context: String, source: io::Error },
}

impl UpdateError {
    /// Construct an invalid-update error.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::InvalidUpdate {
            message: message.into(),
        }
    }

    /// Construct an I/O error.
    pub fn io(context: impl Into<String>, source: io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }

    /// Stable error class reported by the CLI.
    #[must_use]
    pub const fn code(&self) -> ErrorCode {
        match self {
            Self::Install(error) => error.code(),
            Self::NotFound { .. } => ErrorCode::NotFound,
            Self::Io { .. } => ErrorCode::Io,
            Self::InvalidUpdate { .. }
            | Self::ParentStillRunning { .. }
            | Self::HealthCheck { .. }
            | Self::EngineStart { .. }
            | Self::RollbackFailed { .. }
            | Self::Json { .. } => ErrorCode::InvalidState,
        }
    }
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Install(error) => write!(f, "{error}"),
            Self::InvalidUpdate { message } => f.write_str(message),
            Self::ParentStillRunning { pid } => write!(
                f,
                "engine process {pid} is still running; update was not applied"
            ),
            Self::HealthCheck { message } => {
                write!(f, "staged engine failed its health check: {message}")
            }
            Self::EngineStart { message } => {
                write!(f, "failed to start the new engine: {message}")
            }
            Self::RollbackFailed { message } => {
                write!(f, "update failed and rollback failed: {message}")
            }
            Self::NotFound { what } => write!(f, "{what} was not found"),
            Self::Json { path, source } => {
                write!(f, "failed to parse JSON at {path:?}: {source}")
            }
            Self::Io { context, source } => write!(f, "{context}: {source}"),
        }
    }
}

impl std::error::Error for UpdateError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Install(error) => Some(error),
            Self::Json { source, .. } => Some(source),
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl From<InstallError> for UpdateError {
    fn from(error: InstallError) -> Self {
        Self::Install(error)
    }
}

impl From<serde_json::Error> for UpdateError {
    fn from(source: serde_json::Error) -> Self {
        Self::Json {
            path: "<memory>".to_owned(),
            source,
        }
    }
}