//! Typed errors for the WebAssembly effect host.

use std::fmt;

/// Errors returned by [`WasmHost`](super::WasmHost) and
/// [`WasmEffect`](super::WasmEffect).
///
/// Every variant has a stable [`HostError::code`] so CLI and daemon callers can
/// branch on machine-readable reasons without parsing messages.
#[derive(Debug)]
pub enum HostError {
    /// The plugin is installed but disabled in the registry.
    Disabled(String),
    /// The manifest does not declare the capability the entrypoint needs.
    MissingCapability {
        plugin: String,
        capability: &'static str,
    },
    /// The manifest declares a permission the embedder did not grant.
    MissingPermission {
        plugin: String,
        permission: &'static str,
    },
    /// The manifest has no checksum and the host requires one.
    UnsignedPlugin(String),
    /// The entrypoint bytes do not match the manifest checksum.
    Checksum(String),
    /// The entrypoint path escapes the plugin directory.
    UnsafeEntrypoint(String),
    /// The manifest is invalid or unsupported.
    Manifest(String),
    /// The module imports a function that is not on the host allowlist.
    UnsupportedImport { module: String, name: String },
    /// The guest does not implement the documented ABI correctly.
    Abi { plugin: String, detail: String },
    /// The guest reported a non-zero status in its result descriptor.
    GuestFailure { plugin: String, status: u32 },
    /// The guest trapped (out of bounds, unreachable, stack overflow, ...).
    Trap { plugin: String, detail: String },
    /// The guest exceeded its deterministic fuel budget.
    FuelExhausted { plugin: String, fuel: u64 },
    /// A host-side resource limit was exceeded.
    ResourceLimit { plugin: String, detail: String },
    /// The caller passed invalid input to the host.
    InvalidInput(String),
    /// A host panic was caught and the effect instance was poisoned.
    Panicked { plugin: String, detail: String },
    /// The instance trapped earlier and can no longer be used.
    Poisoned(String),
    /// The entrypoint could not be read from disk.
    Io(String),
    /// The runtime could not be configured or a module could not be compiled.
    Backend(String),
}

impl HostError {
    /// Stable machine-readable error code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Disabled(_) => "plugin.disabled",
            Self::MissingCapability { .. } => "plugin.missing_capability",
            Self::MissingPermission { .. } => "plugin.missing_permission",
            Self::UnsignedPlugin(_) => "plugin.unsigned",
            Self::Checksum(_) => "plugin.checksum",
            Self::UnsafeEntrypoint(_) => "plugin.unsafe_path",
            Self::Manifest(_) => "plugin.manifest",
            Self::UnsupportedImport { .. } => "plugin.unsupported_import",
            Self::Abi { .. } => "plugin.abi",
            Self::GuestFailure { .. } => "plugin.guest_failure",
            Self::Trap { .. } => "plugin.trap",
            Self::FuelExhausted { .. } => "plugin.fuel_exhausted",
            Self::ResourceLimit { .. } => "plugin.resource_limit",
            Self::InvalidInput(_) => "plugin.invalid_input",
            Self::Panicked { .. } => "plugin.panicked",
            Self::Poisoned(_) => "plugin.poisoned",
            Self::Io(_) => "plugin.io",
            Self::Backend(_) => "plugin.backend",
        }
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disabled(id) => write!(formatter, "plugin `{id}` is disabled"),
            Self::MissingCapability { plugin, capability } => write!(
                formatter,
                "plugin `{plugin}` does not declare the `{capability}` capability"
            ),
            Self::MissingPermission { plugin, permission } => write!(
                formatter,
                "plugin `{plugin}` requires the `{permission}` permission, which was not granted"
            ),
            Self::UnsignedPlugin(id) => write!(
                formatter,
                "plugin `{id}` has no checksum and the host requires signed plugins"
            ),
            Self::Checksum(message) => write!(formatter, "checksum failure: {message}"),
            Self::UnsafeEntrypoint(message) => write!(formatter, "unsafe entrypoint: {message}"),
            Self::Manifest(message) => write!(formatter, "invalid manifest: {message}"),
            Self::UnsupportedImport { module, name } => write!(
                formatter,
                "plugin imports `{module}.{name}`, which the sandbox does not provide"
            ),
            Self::Abi { plugin, detail } => {
                write!(formatter, "plugin `{plugin}` violates the effect ABI: {detail}")
            }
            Self::GuestFailure { plugin, status } => write!(
                formatter,
                "plugin `{plugin}` reported failure status {status}"
            ),
            Self::Trap { plugin, detail } => {
                write!(formatter, "plugin `{plugin}` trapped: {detail}")
            }
            Self::FuelExhausted { plugin, fuel } => write!(
                formatter,
                "plugin `{plugin}` exhausted its fuel budget of {fuel}"
            ),
            Self::ResourceLimit { plugin, detail } => write!(
                formatter,
                "plugin `{plugin}` exceeded a resource limit: {detail}"
            ),
            Self::InvalidInput(message) => formatter.write_str(message),
            Self::Panicked { plugin, detail } => {
                write!(formatter, "plugin `{plugin}` caused an isolated host panic: {detail}")
            }
            Self::Poisoned(id) => write!(
                formatter,
                "plugin `{id}` instance is poisoned after a trap and must be reloaded"
            ),
            Self::Io(message) => write!(formatter, "plugin I/O error: {message}"),
            Self::Backend(message) => write!(formatter, "WebAssembly backend error: {message}"),
        }
    }
}

impl std::error::Error for HostError {}