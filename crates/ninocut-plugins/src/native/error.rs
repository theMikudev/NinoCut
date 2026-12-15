//! Typed errors for the native effect host.

use std::fmt;

/// Errors returned by [`NativeHost`](super::NativeHost) and
/// [`NativeEffect`](super::NativeEffect).
///
/// Every variant has a stable [`NativeError::code`] so callers can branch on
/// machine-readable reasons without parsing messages. The code strings mirror
/// the WebAssembly host wherever the meaning is the same.
#[derive(Debug)]
pub enum NativeError {
    /// The plugin is installed but disabled in the registry.
    Disabled(String),
    /// The manifest does not declare the `effect` capability.
    MissingCapability {
        plugin: String,
        capability: &'static str,
    },
    /// The manifest declares a permission the embedder did not grant.
    MissingPermission {
        plugin: String,
        permission: &'static str,
    },
    /// The manifest has no native entrypoint.
    MissingEntrypoint(String),
    /// The manifest has no checksum and the host requires one.
    UnsignedPlugin(String),
    /// The library bytes do not match the manifest checksum.
    Checksum(String),
    /// The entrypoint path escapes the plugin directory.
    UnsafeEntrypoint(String),
    /// The manifest is invalid or unsupported.
    Manifest(String),
    /// The plugin violates the documented ABI (symbols, descriptor, version).
    Abi { plugin: String, detail: String },
    /// The plugin returned a non-zero status from `process`.
    EffectFailure { plugin: String, status: u32 },
    /// A host-side resource limit was exceeded.
    ResourceLimit { plugin: String, detail: String },
    /// The host already owns its maximum number of effect instances.
    InstanceLimit { limit: usize },
    /// The caller passed invalid input to the host.
    InvalidInput(String),
    /// The entrypoint could not be read from disk.
    Io(String),
    /// The dynamic library could not be loaded or a symbol could not be resolved.
    Backend(String),
}

impl NativeError {
    /// Stable machine-readable error code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Disabled(_) => "plugin.disabled",
            Self::MissingCapability { .. } => "plugin.missing_capability",
            Self::MissingPermission { .. } => "plugin.missing_permission",
            Self::MissingEntrypoint(_) => "plugin.native_entrypoint",
            Self::UnsignedPlugin(_) => "plugin.unsigned",
            Self::Checksum(_) => "plugin.checksum",
            Self::UnsafeEntrypoint(_) => "plugin.unsafe_path",
            Self::Manifest(_) => "plugin.manifest",
            Self::Abi { .. } => "plugin.abi",
            Self::EffectFailure { .. } => "plugin.effect_failure",
            Self::ResourceLimit { .. } => "plugin.resource_limit",
            Self::InstanceLimit { .. } => "plugin.instance_limit",
            Self::InvalidInput(_) => "plugin.invalid_input",
            Self::Io(_) => "plugin.io",
            Self::Backend(_) => "plugin.backend",
        }
    }
}

impl fmt::Display for NativeError {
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
            Self::MissingEntrypoint(id) => {
                write!(formatter, "plugin `{id}` declares no native entrypoint")
            }
            Self::UnsignedPlugin(id) => write!(
                formatter,
                "plugin `{id}` has no checksum and the native host requires signed plugins"
            ),
            Self::Checksum(message) => write!(formatter, "checksum failure: {message}"),
            Self::UnsafeEntrypoint(message) => write!(formatter, "unsafe entrypoint: {message}"),
            Self::Manifest(message) => write!(formatter, "invalid manifest: {message}"),
            Self::Abi { plugin, detail } => {
                write!(formatter, "plugin `{plugin}` violates the native ABI: {detail}")
            }
            Self::EffectFailure { plugin, status } => write!(
                formatter,
                "plugin `{plugin}` reported failure status {status}"
            ),
            Self::ResourceLimit { plugin, detail } => write!(
                formatter,
                "plugin `{plugin}` exceeded a resource limit: {detail}"
            ),
            Self::InstanceLimit { limit } => write!(
                formatter,
                "native host already owns {limit} effect instances"
            ),
            Self::InvalidInput(message) => formatter.write_str(message),
            Self::Io(message) => write!(formatter, "plugin I/O error: {message}"),
            Self::Backend(message) => write!(formatter, "native loader error: {message}"),
        }
    }
}

impl std::error::Error for NativeError {}