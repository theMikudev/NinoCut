//! `libloading`-backed native effect loader.
//!
//! Every symbol is resolved once, in [`NativeLoader::open`], so later `process`
//! calls only go through copied function pointers. The loaded [`Library`] is
//! kept alive for as long as the API value exists; effect instances are
//! destroyed before the library is dropped.
//!
//! Loading a native library is inherently unsafe: its platform initializers and
//! every exported function run in the host process with full privileges. The
//! host treats native plugins as opt-in and verifies the manifest checksum
//! before calling this loader.

use std::ffi::{c_char, c_void};
use std::fmt;
use std::path::Path;

use libloading::Library;

use super::abi::{
    EffectBuffer, NativeDescriptor, MAX_DESCRIPTOR_STRING_BYTES, NATIVE_ABI_VERSION, RawDescriptor,
    EXPORT_ABI_VERSION, EXPORT_CREATE, EXPORT_DESCRIPTOR, EXPORT_DESTROY, EXPORT_PROCESS,
    STATUS_INVALID_ARGUMENT,
};
use super::api::{NativeApi, NativeLoader};
use super::error::NativeError;

type AbiVersionFn = unsafe extern "C" fn() -> u32;
type DescriptorFn = unsafe extern "C" fn() -> *const RawDescriptor;
type CreateFn = unsafe extern "C" fn() -> *mut c_void;
type ProcessFn = unsafe extern "C" fn(
    *mut c_void,
    *mut u8,
    u32,
    u32,
    u32,
    *const u8,
    u32,
) -> u32;
type DestroyFn = unsafe extern "C" fn(*mut c_void);

/// Loads native effect libraries from the host filesystem with `libloading`.
#[derive(Debug, Clone, Copy, Default)]
pub struct DynamicLibraryLoader;

/// A loaded native effect library and its resolved ABI symbols.
pub struct DynamicLibraryApi {
    // Held only to keep the library resident while instances exist.
    _library: Library,
    plugin: String,
    descriptor: NativeDescriptor,
    create: CreateFn,
    process: ProcessFn,
    destroy: DestroyFn,
}

impl NativeLoader for DynamicLibraryLoader {
    type Api = DynamicLibraryApi;

    fn open(&self, plugin: &str, path: &Path) -> Result<Self::Api, NativeError> {
        // SAFETY: the host resolved the entrypoint inside the installed plugin
        // directory, verified the file size, and matched its BLAKE3 checksum
        // against the manifest. Loading executes platform initializers; that
        // is the documented, opt-in risk of the native host.
        let library = unsafe { Library::new(path) }.map_err(|error| {
            NativeError::Backend(format!("cannot load `{}`: {error}", path.display()))
        })?;

        let abi_version: AbiVersionFn =
            resolve_symbol(&library, EXPORT_ABI_VERSION).map_err(|detail| NativeError::Abi {
                plugin: plugin.to_string(),
                detail,
            })?;
        // SAFETY: the symbol has the documented `uint32_t (void)` signature;
        // the ABI requires the call to be free of arguments and side effects.
        let reported_version = unsafe { abi_version() };
        if reported_version != NATIVE_ABI_VERSION {
            return Err(NativeError::Abi {
                plugin: plugin.to_string(),
                detail: format!(
                    "library reports ABI version {reported_version}, expected {NATIVE_ABI_VERSION}"
                ),
            });
        }

        let descriptor_export: DescriptorFn =
            resolve_symbol(&library, EXPORT_DESCRIPTOR).map_err(|detail| NativeError::Abi {
                plugin: plugin.to_string(),
                detail,
            })?;
        // SAFETY: the ABI version matched above, so calling the descriptor
        // export cannot observe an incompatible struct layout.
        let raw = unsafe { descriptor_export() };
        if raw.is_null() {
            return Err(NativeError::Abi {
                plugin: plugin.to_string(),
                detail: "descriptor export returned NULL".to_string(),
            });
        }
        // SAFETY: the ABI requires a pointer to a static descriptor that stays
        // valid while the library is loaded. Non-null was checked above.
        let raw = unsafe { &*raw };
        if raw.abi_version != NATIVE_ABI_VERSION {
            return Err(NativeError::Abi {
                plugin: plugin.to_string(),
                detail: format!(
                    "descriptor ABI version {}, expected {NATIVE_ABI_VERSION}",
                    raw.abi_version
                ),
            });
        }
        let descriptor = NativeDescriptor {
            abi_version: raw.abi_version,
            kind: raw.kind,
            name: read_descriptor_string(plugin, "name", raw.name)?,
            version: read_descriptor_string(plugin, "version", raw.version)?,
        };

        let create: CreateFn =
            resolve_symbol(&library, EXPORT_CREATE).map_err(|detail| NativeError::Abi {
                plugin: plugin.to_string(),
                detail,
            })?;
        let process: ProcessFn =
            resolve_symbol(&library, EXPORT_PROCESS).map_err(|detail| NativeError::Abi {
                plugin: plugin.to_string(),
                detail,
            })?;
        let destroy: DestroyFn =
            resolve_symbol(&library, EXPORT_DESTROY).map_err(|detail| NativeError::Abi {
                plugin: plugin.to_string(),
                detail,
            })?;

        Ok(DynamicLibraryApi {
            _library: library,
            plugin: plugin.to_string(),
            descriptor,
            create,
            process,
            destroy,
        })
    }
}

impl NativeApi for DynamicLibraryApi {
    type Instance = *mut c_void;

    fn descriptor(&self) -> Result<NativeDescriptor, NativeError> {
        Ok(self.descriptor.clone())
    }

    fn create(&self) -> Result<Self::Instance, NativeError> {
        // SAFETY: `create` has the documented `void *(void)` signature and was
        // resolved from the verified library. A NULL result is mapped to an
        // error instead of being dereferenced.
        let instance = unsafe { (self.create)() };
        if instance.is_null() {
            return Err(NativeError::Abi {
                plugin: self.plugin.clone(),
                detail: "create returned NULL".to_string(),
            });
        }
        Ok(instance)
    }

    fn process(
        &self,
        instance: &mut Self::Instance,
        buffer: &mut EffectBuffer<'_>,
        params: &[u8],
    ) -> u32 {
        if (*instance).is_null() {
            return STATUS_INVALID_ARGUMENT;
        }
        let Ok(params_len) = u32::try_from(params.len()) else {
            return STATUS_INVALID_ARGUMENT;
        };
        let params_ptr = if params.is_empty() {
            std::ptr::null()
        } else {
            params.as_ptr()
        };
        // SAFETY: the host validated `width`, `height`, and `stride` against
        // `buffer.rgba.len()`, and `params` is a live slice for the duration of
        // the call. `instance` was created by this library's `create` export
        // and is still alive because the host owns it.
        unsafe {
            (self.process)(
                *instance,
                buffer.rgba.as_mut_ptr(),
                buffer.width,
                buffer.height,
                buffer.stride,
                params_ptr,
                params_len,
            )
        }
    }

    fn destroy(&self, instance: Self::Instance) {
        if !instance.is_null() {
            // SAFETY: `instance` was returned by this library's `create`
            // export and is destroyed exactly once, when the owning
            // `NativeEffect` drops.
            unsafe { (self.destroy)(instance) };
        }
    }
}

impl fmt::Debug for DynamicLibraryApi {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DynamicLibraryApi")
            .field("plugin", &self.plugin)
            .field("descriptor", &self.descriptor)
            .finish_non_exhaustive()
    }
}

/// Resolves a symbol whose Rust type matches the documented C signature.
///
/// The caller picks `T`; every call site uses one of the `unsafe extern "C"`
/// aliases above, so a mismatch would be a host bug, not plugin input.
fn resolve_symbol<T: Copy>(library: &Library, name: &str) -> Result<T, String> {
    // SAFETY: `name` names an export documented in `abi`, and `T` is the
    // matching function pointer type. The library stays loaded while the copied
    // pointer is used.
    let symbol = unsafe { library.get::<T>(name.as_bytes()) }
        .map_err(|error| format!("missing export `{name}`: {error}"))?;
    Ok(*symbol)
}

fn read_descriptor_string(
    plugin: &str,
    field: &str,
    pointer: *const c_char,
) -> Result<String, NativeError> {
    if pointer.is_null() {
        return Err(NativeError::Abi {
            plugin: plugin.to_string(),
            detail: format!("descriptor {field} is NULL"),
        });
    }
    // Scan at most the documented limit plus one byte so a malformed
    // descriptor without a terminator cannot cause an unbounded read.
    let mut length = 0usize;
    while length <= MAX_DESCRIPTOR_STRING_BYTES {
        // SAFETY: the ABI requires a static NUL-terminated string in memory
        // owned by the library; the pointer was checked non-null above. The
        // loop stops at the documented limit even if the terminator is missing.
        if unsafe { *pointer.add(length) } == 0 {
            break;
        }
        length += 1;
    }
    if length > MAX_DESCRIPTOR_STRING_BYTES {
        return Err(NativeError::Abi {
            plugin: plugin.to_string(),
            detail: format!("descriptor {field} must be 1 to 128 bytes"),
        });
    }
    // SAFETY: length counts bytes before the terminator (or the limit), so the
    // slice stays inside the string the plugin exported.
    let bytes = unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), length) };
    let text = std::str::from_utf8(bytes).map_err(|error| NativeError::Abi {
        plugin: plugin.to_string(),
        detail: format!("descriptor {field} is not UTF-8: {error}"),
    })?;
    if text.is_empty() {
        return Err(NativeError::Abi {
            plugin: plugin.to_string(),
            detail: format!("descriptor {field} must be 1 to 128 bytes"),
        });
    }
    Ok(text.to_string())
}