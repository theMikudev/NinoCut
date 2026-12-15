//! Plugin manifests, capability declarations, a local registry, a sandboxed
//! WebAssembly effect host, and a signed static marketplace index.
//!
//! - [`manifest`] defines the versioned plugin manifest, capabilities, and
//!   permissions.
//! - [`registry`] installs, lists, searches, enables, and removes local
//!   plugins with checksum verification.
//! - [`index`] verifies Ed25519-signed marketplace records and exposes only
//!   accepted records.
//! - [`marketplace`] refreshes and searches a cached signed index and installs
//!   or publishes plugin payloads from file or in-memory sources, without
//!   network access.
//! - [`wasm`] (feature `wasm`, enabled by default) runs effect plugins in
//!   `wasmtime` without WASI, networking, filesystem, process, or clock access.
//! - [`native`] (feature `native`, enabled by default) is the opt-in,
//!   less-trusted C ABI host for native effect libraries.
//!
//! Errors are typed: registry operations return [`PluginError`], index loading
//! returns [`index::IndexError`], the marketplace client returns
//! [`marketplace::MarketplaceError`], the WebAssembly host returns
//! [`wasm::HostError`], and the native host returns [`native::NativeError`].
//! Each type exposes stable machine-readable `code()` strings.

use std::fmt;
use std::io;

mod hex;

pub mod index;
pub mod manifest;
pub mod marketplace;
#[cfg(feature = "native")]
pub mod native;
pub mod registry;
#[cfg(feature = "wasm")]
pub mod wasm;

pub use index::{
    record_signing_payload, sign_record, IndexError, IndexRejection, IndexTrust, MarketplaceIndex,
    PluginRecord, RejectedRecord, VerifiedIndex, VerifiedRecord, INDEX_SCHEMA,
};
pub use manifest::{
    Entrypoints, PluginCapability, PluginManifest, PluginPermission, PLUGIN_API_VERSION,
    PLUGIN_SCHEMA,
};
pub use marketplace::{
    build_record, IndexSource, LocalFile, MarketplaceClient, MarketplaceError, MarketplaceQuery,
    MemoryIndex, MemoryPayloads, PayloadSource, PublishReport, PublishRequest, RefreshReport,
    INDEX_FILE, MAX_INDEX_BYTES, MAX_PAYLOAD_BYTES,
};
#[cfg(feature = "native")]
pub use native::{
    DynamicLibraryApi, DynamicLibraryLoader, EffectBuffer, NativeApi, NativeDescriptor,
    NativeEffect, NativeEffectInput, NativeEffectLimits, NativeError, NativeHost, NativeLoader,
    RawDescriptor, BYTES_PER_PIXEL, EXPORT_ABI_VERSION, EXPORT_CREATE, EXPORT_DESCRIPTOR,
    EXPORT_DESTROY, EXPORT_PROCESS, MAX_DESCRIPTOR_STRING_BYTES, NATIVE_ABI_NAME,
    NATIVE_ABI_VERSION, NATIVE_KIND_EFFECT, STATUS_FAILED, STATUS_INVALID_ARGUMENT, STATUS_OK,
    STATUS_UNSUPPORTED,
};
pub use registry::{InstalledPlugin, PluginRegistry};
#[cfg(feature = "wasm")]
pub use wasm::{
    EffectInput, EffectLimits, EffectOutput, HostError, WasmEffect, WasmHost, EFFECT_ABI_NAME,
    EFFECT_ABI_VERSION,
};

pub type PluginResult<T> = Result<T, PluginError>;

#[derive(Debug)]
pub enum PluginError {
    Invalid(String),
    Io(io::Error),
    NotFound(String),
    AlreadyInstalled(String),
    Checksum(String),
    UnsafePath(String),
}

impl PluginError {
    #[must_use]
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }
}

impl fmt::Display for PluginError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => formatter.write_str(message),
            Self::Io(error) => write!(formatter, "I/O error: {error}"),
            Self::NotFound(id) => write!(formatter, "plugin `{id}` is not installed"),
            Self::AlreadyInstalled(id) => {
                write!(formatter, "plugin `{id}` is already installed")
            }
            Self::Checksum(message) => write!(formatter, "checksum failure: {message}"),
            Self::UnsafePath(message) => write!(formatter, "unsafe path: {message}"),
        }
    }
}

impl std::error::Error for PluginError {}

impl From<io::Error> for PluginError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}