//! Shared contracts for NinoCut.
//!
//! This crate holds product constants, the machine-readable error model,
//! build metadata, and path helpers used by the CLI and, later, the engine.
//! It must stay free of CLI, GPU, and platform-specific dependencies.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Serialize;

pub mod color;
pub mod id;
pub mod math;
pub mod time;

pub use color::{BlendMode, Color};
pub use id::{AssetId, IdError, NodeId, PrecompId};
pub use math::{Rect, Transform, Vec2, Vec3, Vec4};
pub use time::{FrameIndex, FrameRate, Time, TimeError};

/// Human-facing product name.
pub const PRODUCT_NAME: &str = "NinoCut";
/// Name of the command-line binary.
pub const CLI_NAME: &str = "ninocut";
/// Version of the machine-readable CLI envelope.
pub const CLI_SCHEMA: &str = "ninocut.cli/v1";
/// Crate version compiled into the binary.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Build metadata reported by `ninocut version`.
#[derive(Debug, Clone, Serialize)]
pub struct BuildInfo {
    pub product: &'static str,
    pub cli: &'static str,
    pub version: &'static str,
    pub os: &'static str,
    pub arch: &'static str,
    pub profile: &'static str,
    /// Commit the binary was built from; set by release CI.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_commit: Option<&'static str>,
    /// CI build identifier for traceability.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build_id: Option<&'static str>,
}

impl BuildInfo {
    #[must_use]
    pub fn current() -> Self {
        Self {
            product: PRODUCT_NAME,
            cli: CLI_NAME,
            version: VERSION,
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            profile: if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            },
            source_commit: option_env!("NINOCUT_SOURCE_COMMIT"),
            build_id: option_env!("NINOCUT_BUILD_ID"),
        }
    }
}

/// Stable error classes shared by every command and consumed by agents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidArgument,
    NotFound,
    InvalidState,
    NotImplemented,
    Io,
    Internal,
}

impl ErrorCode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidArgument => "invalid_argument",
            Self::NotFound => "not_found",
            Self::InvalidState => "invalid_state",
            Self::NotImplemented => "not_implemented",
            Self::Io => "io",
            Self::Internal => "internal",
        }
    }

    /// Process exit code reserved for this error class.
    #[must_use]
    pub const fn exit_code(self) -> u8 {
        match self {
            // Usage errors normally come from `clap`, which exits with 2.
            Self::InvalidArgument => 2,
            Self::NotImplemented => 10,
            Self::NotFound => 20,
            Self::InvalidState => 30,
            Self::Io => 40,
            Self::Internal => 50,
        }
    }
}

/// Machine-readable failure returned inside the CLI envelope.
#[derive(Debug, Clone, Serialize)]
pub struct ErrorInfo {
    pub code: ErrorCode,
    pub message: String,
    /// Optional additive context details (omitted from JSON when empty).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<BTreeMap<String, String>>,
}

impl ErrorInfo {
    #[must_use]
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            context: None,
        }
    }

    /// Attach one deterministic key/value detail to the additive error context.
    #[must_use]
    pub fn with_context(
        mut self,
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        self.context
            .get_or_insert_with(BTreeMap::new)
            .insert(key.into(), value.into());
        self
    }

    #[must_use]
    pub fn not_implemented(command: &str) -> Self {
        Self::new(
            ErrorCode::NotImplemented,
            format!(
                "`{command}` is not implemented in the scaffold; see ROADMAP.md and CHANGELOG.md"
            ),
        )
    }

    #[must_use]
    pub fn io(context: &str, error: impl std::fmt::Display) -> Self {
        Self::new(ErrorCode::Io, format!("{context}: {error}"))
    }
}

/// Default installation root: `%LOCALAPPDATA%\NinoCut` on Windows, or
/// `$XDG_DATA_HOME/NinoCut` / `$HOME/.local/share/NinoCut` on Unix.
///
/// Falls back to `./NinoCut` only when the platform base variable is
/// unavailable, which can happen in stripped-down build environments. The
/// installer refuses to install into an unscoped fallback path.
#[must_use]
pub fn default_install_root() -> PathBuf {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
        });
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".local").join("share"))
        })
        .unwrap_or_else(|| {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
        });
    base.join(PRODUCT_NAME)
}

#[cfg(test)]
mod tests {
    use super::ErrorCode;

    #[test]
    fn exit_codes_are_stable() {
        assert_eq!(ErrorCode::InvalidArgument.exit_code(), 2);
        assert_eq!(ErrorCode::NotImplemented.exit_code(), 10);
        assert_eq!(ErrorCode::NotFound.exit_code(), 20);
        assert_eq!(ErrorCode::InvalidState.exit_code(), 30);
        assert_eq!(ErrorCode::Io.exit_code(), 40);
        assert_eq!(ErrorCode::Internal.exit_code(), 50);
    }

    #[test]
    fn error_codes_have_cli_names() {
        assert_eq!(ErrorCode::NotImplemented.as_str(), "not_implemented");
        assert_eq!(ErrorCode::InvalidArgument.as_str(), "invalid_argument");
    }
}