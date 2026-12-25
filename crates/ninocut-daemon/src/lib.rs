//! Local engine daemon, IPC protocol, and render job lifecycle.
//!
//! The daemon binds only to loopback and requires a per-session token. The CLI
//! talks to it through newline-delimited JSON.

use std::fmt;
use std::io;

pub mod jobs;
pub mod protocol;
pub mod server;
pub mod session;

pub use jobs::{JobExecutor, JobManager, JobReporter, JobSnapshot, JobState, RenderJob};
pub use protocol::{ClientMessage, Request, Response, DAEMON_SCHEMA};
pub use server::{DaemonConfig, DaemonServer};
pub use session::{SessionScope, SESSIONS_DIR_ENV};

pub type DaemonResult<T> = Result<T, DaemonError>;

#[derive(Debug)]
pub enum DaemonError {
    Invalid(String),
    NotFound(String),
    Io(io::Error),
    Job(String),
    Session(String),
    Containment(String),
    Shutdown,
}

impl DaemonError {
    #[must_use]
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }

    #[must_use]
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::NotFound(message.into())
    }

    /// Stable snake_case error class returned in daemon protocol responses.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "invalid_argument",
            Self::NotFound(_) => "not_found",
            Self::Io(_) => "io",
            Self::Job(_) | Self::Session(_) | Self::Containment(_) | Self::Shutdown => {
                "invalid_state"
            }
        }
    }
}

impl fmt::Display for DaemonError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => formatter.write_str(message),
            Self::NotFound(message) => formatter.write_str(message),
            Self::Io(error) => write!(formatter, "I/O error: {error}"),
            Self::Job(message) => write!(formatter, "job error: {message}"),
            Self::Session(message) => write!(formatter, "session error: {message}"),
            Self::Containment(message) => write!(formatter, "containment error: {message}"),
            Self::Shutdown => formatter.write_str("daemon is shutting down"),
        }
    }
}

impl std::error::Error for DaemonError {}

impl From<io::Error> for DaemonError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}