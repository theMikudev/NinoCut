//! Typed errors for the plugin marketplace client.

use std::fmt;
use std::io;

use crate::PluginError;

/// Errors returned by marketplace index, HTTP, release, and install operations.
#[derive(Debug)]
pub enum MarketplaceError {
    Io(io::Error),
    Manifest(String),
    Invalid(String),
    InvalidWasm(String),
    InvalidPackage(String),
    IncompatiblePackage(String),
    NotFound(String),
    AlreadyInstalled(String),
    Ambiguous {
        selector: String,
        candidates: Vec<String>,
    },
    Checksum(String),
    UnsafePath(String),
    ResourceLimit(String),
    Unsupported(String),
    SuiteNotIndexed {
        repository: String,
    },
    Network(String),
    Http {
        url: String,
        status: u16,
    },
}

impl MarketplaceError {
    /// Stable machine-readable error code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Io(_) => "plugin.marketplace.io",
            Self::Manifest(_) => "plugin.marketplace.manifest",
            Self::Invalid(_) => "plugin.marketplace.invalid",
            Self::InvalidWasm(_) => "plugin.marketplace.invalid_wasm",
            Self::InvalidPackage(_) => "plugin.marketplace.invalid_package",
            Self::IncompatiblePackage(_) => "plugin.marketplace.incompatible_package",
            Self::NotFound(_) => "plugin.marketplace.not_found",
            Self::AlreadyInstalled(_) => "plugin.marketplace.already_installed",
            Self::Ambiguous { .. } => "plugin.marketplace.ambiguous",
            Self::Checksum(_) => "plugin.marketplace.checksum",
            Self::UnsafePath(_) => "plugin.marketplace.unsafe_path",
            Self::ResourceLimit(_) => "plugin.marketplace.resource_limit",
            Self::Unsupported(_) => "plugin.marketplace.unsupported",
            Self::SuiteNotIndexed { .. } => "plugin.marketplace.suite_not_indexed",
            Self::Network(_) => "plugin.marketplace.network",
            Self::Http { .. } => "plugin.marketplace.http",
        }
    }
}

impl fmt::Display for MarketplaceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "marketplace I/O error: {error}"),
            Self::Manifest(message) => write!(formatter, "invalid plugin metadata: {message}"),
            Self::Invalid(message) => formatter.write_str(message),
            Self::InvalidWasm(message) => write!(formatter, "invalid plugin.wasm: {message}"),
            Self::InvalidPackage(message) => write!(formatter, "invalid plugin package: {message}"),
            Self::IncompatiblePackage(message) => {
                write!(formatter, "incompatible plugin package: {message}")
            }
            Self::NotFound(message) => formatter.write_str(message),
            Self::AlreadyInstalled(id) => write!(formatter, "plugin `{id}` is already installed"),
            Self::Ambiguous {
                selector,
                candidates,
            } => write!(
                formatter,
                "plugin selector `{selector}` is ambiguous; matching repositories: {}",
                candidates.join(", ")
            ),
            Self::Checksum(message) => write!(formatter, "checksum failure: {message}"),
            Self::UnsafePath(message) => write!(formatter, "unsafe path: {message}"),
            Self::ResourceLimit(message) => write!(formatter, "resource limit: {message}"),
            Self::Unsupported(message) => formatter.write_str(message),
            Self::SuiteNotIndexed { repository } => write!(
                formatter,
                "repository `{repository}` declares a plugin suite but its cached marketplace index entry is not marked suite=true; add GitHub topics `NinoCut-suite` and `NinoCut-marketplace`, then run `ninocut plugin marketplace-refresh`"
            ),
            Self::Network(message) => write!(formatter, "network error: {message}"),
            Self::Http { url, status } => {
                write!(formatter, "HTTP status {status} from `{url}`")
            }
        }
    }
}

impl std::error::Error for MarketplaceError {}

impl From<io::Error> for MarketplaceError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<PluginError> for MarketplaceError {
    fn from(error: PluginError) -> Self {
        match error {
            PluginError::Invalid(message) => Self::Invalid(message),
            PluginError::Io(error) => Self::Io(error),
            PluginError::NotFound(message) => Self::NotFound(message),
            PluginError::AlreadyInstalled(id) => Self::AlreadyInstalled(id),
            PluginError::Checksum(message) => Self::Checksum(message),
            PluginError::UnsafePath(message) | PluginError::UnsafePackage(message) => {
                Self::UnsafePath(message)
            }
            PluginError::PackageLimit(message) => Self::ResourceLimit(message),
            PluginError::IncompatiblePackage(message) => Self::IncompatiblePackage(message),
        }
    }
}
