//! Documented C ABI for native effect plugins (`ninocut.native.effect/v1`).
//!
//! Native plugins are **opt-in and less trusted than WebAssembly plugins**.
//! A dynamic library runs in the host process with the host's privileges; the
//! ABI below only fixes calling conventions and buffer layout. It is not a
//! sandbox. The host loads a library only after the manifest entrypoint was
//! validated, the BLAKE3 checksum matched, and every declared permission was
//! explicitly granted.
//!
//! A plugin library exports exactly these five symbols:
//!
//! | Export | C signature | Meaning |
//! | --- | --- | --- |
//! | `ninocut_effect_abi_version` | `uint32_t (void)` | returns [`NATIVE_ABI_VERSION`] |
//! | `ninocut_effect_descriptor` | `const struct ninocut_effect_descriptor *(void)` | static descriptor |
//! | `ninocut_effect_create` | `void *(void)` | creates an instance, `NULL` on failure |
//! | `ninocut_effect_process` | `uint32_t (void *instance, uint8_t *pixels, uint32_t width, uint32_t height, uint32_t stride, const uint8_t *params, uint32_t params_len)` | runs in place |
//! | `ninocut_effect_destroy` | `void (void *instance)` | releases an instance |
//!
//! The C descriptor layout matches [`RawDescriptor`]:
//!
//! ```c
//! struct ninocut_effect_descriptor {
//!     uint32_t abi_version;  /* must be 1 */
//!     uint32_t kind;         /* must be 1 (effect) */
//!     const char *name;      /* static, NUL-terminated UTF-8, 1..=128 bytes */
//!     const char *version;   /* static, NUL-terminated semantic version */
//! };
//! ```
//!
//! The descriptor and both strings must stay valid until the library is
//! unloaded. The host reads `abi_version` from the raw struct only after the
//! separate `ninocut_effect_abi_version` export matched, so an incompatible
//! descriptor layout is never dereferenced.
//!
//! ## Buffer contract
//!
//! `pixels` points to a mutable RGBA8 buffer of `height` rows. `stride` is the
//! byte distance between rows and is at least `width * 4`; the host always
//! passes a tightly packed buffer (`stride == width * 4`). The plugin writes
//! exactly `width * 4` bytes per row and must not touch row padding. Pixels are
//! premultiplied alpha; the host does not convert.
//!
//! `params` is an opaque caller blob of `params_len` bytes. It is `NULL` only
//! when `params_len` is zero, and the plugin must not read it otherwise.
//!
//! ## Status codes
//!
//! | Code | Constant | Meaning |
//! | --- | --- | --- |
//! | 0 | [`STATUS_OK`] | success |
//! | 1 | [`STATUS_INVALID_ARGUMENT`] | the plugin rejected the buffer or parameters |
//! | 2 | [`STATUS_UNSUPPORTED`] | the plugin cannot process this configuration |
//! | 3 | [`STATUS_FAILED`] | an unspecified plugin failure |
//!
//! Any other value is treated as a failure. Limits (input/output bytes,
//! parameters, dimensions, instance count, library size) are enforced by
//! [`NativeEffectLimits`] before the plugin is called.

use semver::Version;

use super::error::NativeError;

/// Identifier of the native effect ABI.
pub const NATIVE_ABI_NAME: &str = "ninocut.native.effect/v1";
/// Version of the native effect ABI. The host refuses any other value.
pub const NATIVE_ABI_VERSION: u32 = 1;
/// Descriptor `kind` value for an effect plugin.
pub const NATIVE_KIND_EFFECT: u32 = 1;

/// Export: `uint32_t (void)`.
pub const EXPORT_ABI_VERSION: &str = "ninocut_effect_abi_version";
/// Export: `const struct ninocut_effect_descriptor *(void)`.
pub const EXPORT_DESCRIPTOR: &str = "ninocut_effect_descriptor";
/// Export: `void *(void)`.
pub const EXPORT_CREATE: &str = "ninocut_effect_create";
/// Export: `uint32_t (void *, uint8_t *, uint32_t, uint32_t, uint32_t, const uint8_t *, uint32_t)`.
pub const EXPORT_PROCESS: &str = "ninocut_effect_process";
/// Export: `void (void *)`.
pub const EXPORT_DESTROY: &str = "ninocut_effect_destroy";

/// Status code for a successful `process` call.
pub const STATUS_OK: u32 = 0;
/// Status code for a rejected buffer or parameter blob.
pub const STATUS_INVALID_ARGUMENT: u32 = 1;
/// Status code for an unsupported configuration.
pub const STATUS_UNSUPPORTED: u32 = 2;
/// Status code for an unspecified plugin failure.
pub const STATUS_FAILED: u32 = 3;

/// Maximum length of a descriptor name or version string, in bytes.
pub const MAX_DESCRIPTOR_STRING_BYTES: usize = 128;
/// Bytes per RGBA8 pixel.
pub const BYTES_PER_PIXEL: usize = 4;

/// `#[repr(C)]` descriptor returned by `ninocut_effect_descriptor`.
///
/// The plugin owns this value. It must be static: the host only copies the
/// fields and the two C strings while the library is loaded.
#[repr(C)]
#[derive(Debug)]
pub struct RawDescriptor {
    pub abi_version: u32,
    pub kind: u32,
    pub name: *const std::ffi::c_char,
    pub version: *const std::ffi::c_char,
}

/// Owned, validated form of [`RawDescriptor`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeDescriptor {
    pub abi_version: u32,
    pub kind: u32,
    pub name: String,
    pub version: String,
}

impl NativeDescriptor {
    /// Checks the ABI version, plugin kind, name, and semantic version against
    /// the installed manifest.
    pub fn validate(&self, plugin: &str, manifest_version: &str) -> Result<(), NativeError> {
        if self.abi_version != NATIVE_ABI_VERSION {
            return Err(NativeError::Abi {
                plugin: plugin.to_string(),
                detail: format!(
                    "descriptor ABI version {}, expected {NATIVE_ABI_VERSION}",
                    self.abi_version
                ),
            });
        }
        if self.kind != NATIVE_KIND_EFFECT {
            return Err(NativeError::Abi {
                plugin: plugin.to_string(),
                detail: format!(
                    "descriptor kind {}, expected {NATIVE_KIND_EFFECT} (effect)",
                    self.kind
                ),
            });
        }
        if self.name.trim().is_empty() || self.name.len() > MAX_DESCRIPTOR_STRING_BYTES {
            return Err(NativeError::Abi {
                plugin: plugin.to_string(),
                detail: "descriptor name must be 1 to 128 bytes".to_string(),
            });
        }
        let declared = Version::parse(&self.version).map_err(|error| NativeError::Abi {
            plugin: plugin.to_string(),
            detail: format!("descriptor version `{}` is not semver: {error}", self.version),
        })?;
        let expected = Version::parse(manifest_version).map_err(|error| NativeError::Abi {
            plugin: plugin.to_string(),
            detail: format!("manifest version `{manifest_version}` is not semver: {error}"),
        })?;
        if declared != expected {
            return Err(NativeError::Abi {
                plugin: plugin.to_string(),
                detail: format!(
                    "descriptor version `{}` does not match manifest version `{manifest_version}`",
                    self.version
                ),
            });
        }
        Ok(())
    }
}

/// A mutable RGBA8 buffer passed to [`NativeApi::process`](super::NativeApi).
#[derive(Debug)]
pub struct EffectBuffer<'a> {
    /// Pixel storage, at least `stride * height` bytes.
    pub rgba: &'a mut [u8],
    pub width: u32,
    pub height: u32,
    /// Bytes between the starts of two rows.
    pub stride: u32,
}

impl EffectBuffer<'_> {
    /// Returns the length the buffer needs for these dimensions.
    #[must_use]
    pub fn minimum_len(width: u32, height: u32, stride: u32) -> Option<usize> {
        let stride = stride as usize;
        let row = (width as usize).checked_mul(BYTES_PER_PIXEL)?;
        if stride < row || height == 0 {
            return None;
        }
        stride
            .checked_mul((height as usize).saturating_sub(1))?
            .checked_add(row)
    }
}

/// Caller input for one native effect invocation.
#[derive(Debug)]
pub struct NativeEffectInput<'a> {
    pub width: u32,
    pub height: u32,
    /// Tightly packed RGBA8 pixels, `width * height * 4` bytes. Processed in
    /// place; the plugin writes the result here.
    pub rgba: &'a mut [u8],
    /// Opaque effect parameters.
    pub params: &'a [u8],
}

/// Deterministic resource budget for the native effect host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeEffectLimits {
    /// Maximum size of the dynamic library file.
    pub max_library_bytes: u64,
    /// Maximum input buffer size in bytes.
    pub max_input_bytes: usize,
    /// Maximum output buffer size in bytes.
    pub max_output_bytes: usize,
    /// Maximum parameter blob size in bytes.
    pub max_params_bytes: usize,
    /// Maximum width and height in pixels.
    pub max_dimension: u32,
    /// Maximum number of live effect instances per host.
    pub max_instances: usize,
    /// Require a manifest checksum before loading the library.
    pub require_checksum: bool,
}

impl Default for NativeEffectLimits {
    fn default() -> Self {
        Self {
            max_library_bytes: 64 * 1024 * 1024,
            max_input_bytes: 32 * 1024 * 1024,
            max_output_bytes: 32 * 1024 * 1024,
            max_params_bytes: 64 * 1024,
            max_dimension: 16_384,
            max_instances: 16,
            require_checksum: true,
        }
    }
}

impl NativeEffectLimits {
    /// Rejects budgets that would make the limits meaningless.
    pub fn validate(&self) -> Result<(), NativeError> {
        if self.max_library_bytes == 0 {
            return Err(NativeError::InvalidInput(
                "max_library_bytes must be greater than zero".to_string(),
            ));
        }
        if self.max_input_bytes == 0 || self.max_output_bytes == 0 {
            return Err(NativeError::InvalidInput(
                "input and output budgets must be greater than zero".to_string(),
            ));
        }
        if self.max_params_bytes > 1024 * 1024 {
            return Err(NativeError::InvalidInput(
                "max_params_bytes must not exceed 1 MiB".to_string(),
            ));
        }
        if self.max_dimension == 0 {
            return Err(NativeError::InvalidInput(
                "max_dimension must be greater than zero".to_string(),
            ));
        }
        if self.max_instances == 0 || self.max_instances > 1024 {
            return Err(NativeError::InvalidInput(
                "max_instances must be between 1 and 1024".to_string(),
            ));
        }
        Ok(())
    }
}

/// Computes `width * height * 4` without overflowing.
pub(crate) fn pixel_bytes(width: u32, height: u32) -> Option<usize> {
    (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(BYTES_PER_PIXEL)
}

#[cfg(test)]
mod tests {
    use super::{
        pixel_bytes, EffectBuffer, NativeDescriptor, NativeEffectLimits, NATIVE_ABI_VERSION,
        NATIVE_KIND_EFFECT,
    };

    fn descriptor() -> NativeDescriptor {
        NativeDescriptor {
            abi_version: NATIVE_ABI_VERSION,
            kind: NATIVE_KIND_EFFECT,
            name: "Blur Pro".to_string(),
            version: "1.2.3".to_string(),
        }
    }

    #[test]
    fn default_limits_are_valid_and_invalid_ones_are_rejected() {
        assert!(NativeEffectLimits::default().validate().is_ok());

        let mut limits = NativeEffectLimits::default();
        limits.max_instances = 0;
        assert_eq!(limits.validate().unwrap_err().code(), "plugin.invalid_input");

        let mut limits = NativeEffectLimits::default();
        limits.max_params_bytes = 2 * 1024 * 1024;
        assert!(limits.validate().is_err());

        let mut limits = NativeEffectLimits::default();
        limits.max_dimension = 0;
        assert!(limits.validate().is_err());
    }

    #[test]
    fn validates_descriptors_against_the_manifest() {
        descriptor()
            .validate("com.example.blur", "1.2.3")
            .expect("matching descriptor");

        let mut wrong_abi = descriptor();
        wrong_abi.abi_version = 2;
        assert_eq!(
            wrong_abi
                .validate("com.example.blur", "1.2.3")
                .unwrap_err()
                .code(),
            "plugin.abi"
        );

        let mut wrong_kind = descriptor();
        wrong_kind.kind = 2;
        assert!(wrong_kind.validate("com.example.blur", "1.2.3").is_err());

        let mut wrong_version = descriptor();
        wrong_version.version = "9.9.9".to_string();
        assert!(wrong_version.validate("com.example.blur", "1.2.3").is_err());

        let mut empty_name = descriptor();
        empty_name.name = String::new();
        assert!(empty_name.validate("com.example.blur", "1.2.3").is_err());
    }

    #[test]
    fn computes_buffer_sizes_without_overflow() {
        assert_eq!(pixel_bytes(4, 4), Some(64));
        assert_eq!(pixel_bytes(u32::MAX, u32::MAX), None);
        assert_eq!(EffectBuffer::minimum_len(2, 2, 8), Some(16));
        assert_eq!(EffectBuffer::minimum_len(2, 2, 4), None);
    }
}