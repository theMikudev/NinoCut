//! Native effect plugin host for the versioned C ABI `ninocut.native.effect/v1`.
//!
//! Native plugins are **opt-in and less trusted than WebAssembly plugins**.
//! They run in-process, so a faulty or hostile library can crash or compromise
//! the host; the ABI is a calling convention, not a sandbox. The host therefore
//! loads a library only when all of these hold:
//!
//! - the plugin is enabled in the registry;
//! - the manifest declares the `effect` capability;
//! - every manifest permission is explicitly granted by the embedder;
//! - the manifest has a native entrypoint that stays inside the plugin
//!   directory after canonicalization;
//! - the library bytes match the manifest BLAKE3 checksum (unless the host is
//!   explicitly configured to accept unsigned plugins);
//! - the library descriptor reports ABI version 1, kind `effect`, and the same
//!   semantic version as the manifest.
//!
//! The ABI is documented in [`abi`](self) and mirrored by the constants in
//! this module. Symbol resolution sits behind [`NativeLoader`]/[`NativeApi`],
//! so the policy checks are tested without requiring a C compiler.
//!
//! ```no_run
//! use ninocut_plugins::manifest::PluginPermission;
//! use ninocut_plugins::native::{NativeEffectLimits, NativeHost};
//!
//! let host = NativeHost::new(NativeEffectLimits::default())?;
//! // let mut effect = host.load(&installed_plugin, &[PluginPermission::Gpu])?;
//! // effect.run(&mut input)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod abi;
mod api;
mod dynamic;
mod error;
mod host;

pub use abi::{
    EffectBuffer, NativeDescriptor, NativeEffectInput, NativeEffectLimits, RawDescriptor,
    BYTES_PER_PIXEL, EXPORT_ABI_VERSION, EXPORT_CREATE, EXPORT_DESCRIPTOR, EXPORT_DESTROY,
    EXPORT_PROCESS, MAX_DESCRIPTOR_STRING_BYTES, NATIVE_ABI_NAME, NATIVE_ABI_VERSION,
    NATIVE_KIND_EFFECT, STATUS_FAILED, STATUS_INVALID_ARGUMENT, STATUS_OK, STATUS_UNSUPPORTED,
};
pub use api::{NativeApi, NativeLoader};
pub use dynamic::{DynamicLibraryApi, DynamicLibraryLoader};
pub use error::NativeError;
pub use host::{NativeEffect, NativeHost};