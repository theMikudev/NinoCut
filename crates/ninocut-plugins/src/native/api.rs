//! Abstraction between the native host policy checks and the dynamic library.
//!
//! [`NativeApi`] is the only interface the host uses to talk to a loaded
//! library. [`NativeLoader`] opens a library and returns that interface. Both
//! are traits so tests can drive the real host with an in-memory symbol table
//! instead of requiring a C compiler and a fixture `.dll`.

use std::path::Path;

use super::abi::{EffectBuffer, NativeDescriptor};
use super::error::NativeError;

/// A loaded native effect library.
///
/// Implementations own the library handle and any instance they create.
/// [`process`](NativeApi::process) returns the raw ABI status code; the host
/// turns non-zero values into [`NativeError::EffectFailure`].
pub trait NativeApi {
    /// Opaque per-library instance handle.
    type Instance;

    /// Copies and validates the plugin descriptor.
    fn descriptor(&self) -> Result<NativeDescriptor, NativeError>;

    /// Creates one effect instance.
    fn create(&self) -> Result<Self::Instance, NativeError>;

    /// Runs the effect in place and returns the ABI status code.
    fn process(
        &self,
        instance: &mut Self::Instance,
        buffer: &mut EffectBuffer<'_>,
        params: &[u8],
    ) -> u32;

    /// Releases an instance created by [`create`](NativeApi::create).
    fn destroy(&self, instance: Self::Instance);
}

/// Opens a native effect library for [`NativeHost`](super::NativeHost).
///
/// The host validates the manifest, path, checksum, and limits before calling
/// [`open`](NativeLoader::open), so implementations may assume the path points
/// at a regular file inside the installed plugin directory whose bytes matched
/// the manifest checksum.
pub trait NativeLoader {
    type Api: NativeApi;

    /// Loads the library at `path` and resolves its symbols. `plugin` is the
    /// plugin id, used only for error attribution.
    fn open(&self, plugin: &str, path: &Path) -> Result<Self::Api, NativeError>;
}