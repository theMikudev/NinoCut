//! Local engine daemon, IPC protocol, and render job lifecycle.
//!
//! The daemon binds only to loopback and requires a per-session token. The CLI
//! talks to it through newline-delimited JSON.

use std::fmt;
use std::io;

pub mod jobs;
pub mod protocol;
pub mod server;

pub use jobs::{JobExecutor, JobManager, JobReporter, JobSnapshot, JobState, RenderJob};
pub use protocol::{ClientMessage, Request, Response, DAEMON_SCHEMA};
pub use server::{DaemonConfig, DaemonServer};

pub type DaemonResult<T> = Result<T, DaemonError>;

#[derive(Debug)]
pub enum DaemonError {
    Invalid(String),
    Io(io::Error),
    Job(String),
    Shutdown,
}

impl DaemonError {
    #[must_use]
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }
}

impl fmt::Display for DaemonError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => formatter.write_str(message),
            Self::Io(error) => write!(formatter, "I/O error: {error}"),
            Self::Job(message) => write!(formatter, "job error: {message}"),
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