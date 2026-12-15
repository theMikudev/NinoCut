//! Native effect host: manifest policy checks, entrypoint resolution, checksum
//! verification, descriptor validation, and instance budgeting.
//!
//! The host never guesses: a plugin must be enabled, declare the `effect`
//! capability, and have every manifest permission explicitly granted. The
//! declared native entrypoint must be a relative path that stays inside the
//! installed plugin directory, its BLAKE3 checksum must match the manifest, and
//! the library descriptor must report the same ABI version and semantic version
//! as the manifest before an instance is created.

use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::manifest::{PluginCapability, PluginPermission};
use crate::registry::InstalledPlugin;

use super::abi::{
    pixel_bytes, BYTES_PER_PIXEL, EffectBuffer, NativeDescriptor, NativeEffectInput,
    NativeEffectLimits, STATUS_OK,
};
use super::api::{NativeApi, NativeLoader};
use super::dynamic::DynamicLibraryLoader;
use super::error::NativeError;

/// Creates and loads native effect plugins.
///
/// Generic over [`NativeLoader`] so the policy checks can be tested with an
/// in-memory symbol table. `NativeHost::new` uses the `libloading` loader.
pub struct NativeHost<L: NativeLoader> {
    loader: L,
    limits: NativeEffectLimits,
    live: Arc<AtomicUsize>,
}

impl NativeHost<DynamicLibraryLoader> {
    /// Creates a host that loads real dynamic libraries.
    pub fn new(limits: NativeEffectLimits) -> Result<Self, NativeError> {
        Self::with_loader(DynamicLibraryLoader, limits)
    }
}

impl<L: NativeLoader> NativeHost<L> {
    /// Creates a host with an explicit loader, used by tests and embedders.
    pub fn with_loader(loader: L, limits: NativeEffectLimits) -> Result<Self, NativeError> {
        limits.validate()?;
        Ok(Self {
            loader,
            limits,
            live: Arc::new(AtomicUsize::new(0)),
        })
    }

    #[must_use]
    pub fn limits(&self) -> &NativeEffectLimits {
        &self.limits
    }

    /// Number of effect instances that are currently alive.
    #[must_use]
    pub fn live_instances(&self) -> usize {
        self.live.load(Ordering::Relaxed)
    }

    /// Loads the native entrypoint of an installed plugin.
    ///
    /// Fails before touching the library when the plugin is disabled, lacks the
    /// `effect` capability, or declares a permission that is not in `grants`.
    pub fn load(
        &self,
        plugin: &InstalledPlugin,
        grants: &[PluginPermission],
    ) -> Result<NativeEffect<L::Api>, NativeError> {
        let id = plugin.manifest.id.clone();
        if !plugin.enabled {
            return Err(NativeError::Disabled(id));
        }
        if !plugin
            .manifest
            .capabilities
            .contains(&PluginCapability::Effect)
        {
            return Err(NativeError::MissingCapability {
                plugin: id,
                capability: PluginCapability::Effect.as_str(),
            });
        }
        for permission in &plugin.manifest.permissions {
            if !grants.contains(permission) {
                return Err(NativeError::MissingPermission {
                    plugin: id,
                    permission: permission.as_str(),
                });
            }
        }
        plugin
            .manifest
            .validate()
            .map_err(|error| NativeError::Manifest(format!("{id}: {error}")))?;
        let entrypoint = plugin
            .manifest
            .entrypoints
            .native
            .clone()
            .ok_or_else(|| NativeError::MissingEntrypoint(id.clone()))?;
        let path = resolve_native_entrypoint(&plugin.path, &entrypoint)?;
        let bytes = fs::read(&path)
            .map_err(|error| NativeError::Io(format!("cannot read `{}`: {error}", path.display())))?;
        if bytes.len() as u64 > self.limits.max_library_bytes {
            return Err(NativeError::ResourceLimit {
                plugin: id,
                detail: format!(
                    "library of {} bytes exceeds the {} byte limit",
                    bytes.len(),
                    self.limits.max_library_bytes
                ),
            });
        }
        verify_checksum(
            &id,
            plugin.manifest.checksum.as_deref(),
            &bytes,
            self.limits.require_checksum,
        )?;

        let api = self.loader.open(&id, &path)?;
        let descriptor = api.descriptor()?;
        descriptor.validate(&id, &plugin.manifest.version)?;

        let live = self.live.load(Ordering::Relaxed);
        if live >= self.limits.max_instances {
            return Err(NativeError::InstanceLimit {
                limit: self.limits.max_instances,
            });
        }
        let instance = api.create()?;
        self.live.fetch_add(1, Ordering::Relaxed);
        Ok(NativeEffect {
            api,
            instance: Some(instance),
            plugin: id,
            descriptor,
            limits: self.limits.clone(),
            live: Arc::clone(&self.live),
        })
    }
}

/// One live native effect instance.
///
/// The instance is destroyed when this value drops. Dropping also releases its
/// slot in the host's instance budget. Native code cannot be isolated like a
/// WebAssembly guest: a crashing plugin crashes the host, which is why native
/// plugins are opt-in.
pub struct NativeEffect<A: NativeApi> {
    api: A,
    instance: Option<A::Instance>,
    plugin: String,
    descriptor: NativeDescriptor,
    limits: NativeEffectLimits,
    live: Arc<AtomicUsize>,
}

impl<A: NativeApi> NativeEffect<A> {
    #[must_use]
    pub fn plugin_id(&self) -> &str {
        &self.plugin
    }

    /// Descriptor reported by the library at load time.
    #[must_use]
    pub fn descriptor(&self) -> &NativeDescriptor {
        &self.descriptor
    }

    /// Runs the effect once, in place.
    ///
    /// The buffer must be tightly packed RGBA8. Dimensions, byte sizes, and
    /// parameters are validated against the host limits before the plugin is
    /// called, so an invalid buffer never reaches native code.
    pub fn run(&mut self, input: &mut NativeEffectInput<'_>) -> Result<(), NativeError> {
        let Some(instance) = self.instance.as_mut() else {
            return Err(NativeError::Abi {
                plugin: self.plugin.clone(),
                detail: "effect instance was already destroyed".to_string(),
            });
        };
        let width = input.width;
        let height = input.height;
        let stride = validate_input(&self.plugin, &self.limits, input)?;
        let mut buffer = EffectBuffer {
            rgba: input.rgba,
            width,
            height,
            stride,
        };
        let status = self.api.process(instance, &mut buffer, input.params);
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(NativeError::EffectFailure {
                plugin: self.plugin.clone(),
                status,
            })
        }
    }
}

impl<A: NativeApi> Drop for NativeEffect<A> {
    fn drop(&mut self) {
        if let Some(instance) = self.instance.take() {
            self.api.destroy(instance);
            self.live.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

impl<A: NativeApi> fmt::Debug for NativeEffect<A> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NativeEffect")
            .field("plugin", &self.plugin)
            .field("descriptor", &self.descriptor)
            .field("live", &self.instance.is_some())
            .finish_non_exhaustive()
    }
}

/// Resolves a manifest entrypoint inside the installed plugin directory.
///
/// Rejects absolute paths, parent-directory components, and any file whose
/// canonical location is outside the canonical plugin directory (for example a
/// symlink pointing elsewhere). Returns the canonical file path.
pub(crate) fn resolve_native_entrypoint(
    plugin_dir: &Path,
    entrypoint: &str,
) -> Result<PathBuf, NativeError> {
    let relative = Path::new(entrypoint);
    if entrypoint.trim().is_empty()
        || entrypoint.contains('\\')
        || entrypoint.contains(':')
        || relative.is_absolute()
        || relative.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(NativeError::UnsafeEntrypoint(format!(
            "`{entrypoint}` must be a relative path inside the plugin directory"
        )));
    }
    let canonical_root = fs::canonicalize(plugin_dir).map_err(|error| {
        NativeError::Io(format!(
            "cannot resolve plugin directory `{}`: {error}",
            plugin_dir.display()
        ))
    })?;
    let joined = canonical_root.join(relative);
    let canonical_file = fs::canonicalize(&joined).map_err(|error| {
        NativeError::Io(format!(
            "cannot resolve native entrypoint `{}`: {error}",
            joined.display()
        ))
    })?;
    if !canonical_file.starts_with(&canonical_root) {
        return Err(NativeError::UnsafeEntrypoint(format!(
            "`{entrypoint}` resolves outside the plugin directory"
        )));
    }
    let metadata = fs::metadata(&canonical_file).map_err(|error| {
        NativeError::Io(format!(
            "cannot read metadata for `{}`: {error}",
            canonical_file.display()
        ))
    })?;
    if !metadata.is_file() {
        return Err(NativeError::UnsafeEntrypoint(format!(
            "`{entrypoint}` is not a regular file"
        )));
    }
    Ok(canonical_file)
}

fn validate_input(
    plugin: &str,
    limits: &NativeEffectLimits,
    input: &NativeEffectInput<'_>,
) -> Result<u32, NativeError> {
    if input.width == 0 || input.height == 0 {
        return Err(NativeError::InvalidInput(
            "effect input width and height must be greater than zero".to_string(),
        ));
    }
    if input.width > limits.max_dimension || input.height > limits.max_dimension {
        return Err(NativeError::InvalidInput(format!(
            "effect input {}x{} exceeds the {} pixel limit",
            input.width, input.height, limits.max_dimension
        )));
    }
    let stride = input.width.checked_mul(BYTES_PER_PIXEL as u32).ok_or_else(|| {
        NativeError::InvalidInput("effect input width overflows a stride".to_string())
    })?;
    let expected = pixel_bytes(input.width, input.height).ok_or_else(|| {
        NativeError::InvalidInput("effect input dimensions overflow a byte count".to_string())
    })?;
    if input.rgba.len() != expected {
        return Err(NativeError::InvalidInput(format!(
            "effect input has {} bytes, expected {expected} for {}x{} RGBA8",
            input.rgba.len(),
            input.width,
            input.height
        )));
    }
    if expected > limits.max_input_bytes || expected > limits.max_output_bytes {
        return Err(NativeError::ResourceLimit {
            plugin: plugin.to_string(),
            detail: format!("buffer of {expected} bytes exceeds the host limit"),
        });
    }
    if input.params.len() > limits.max_params_bytes {
        return Err(NativeError::ResourceLimit {
            plugin: plugin.to_string(),
            detail: format!(
                "parameters of {} bytes exceed the {} byte limit",
                input.params.len(),
                limits.max_params_bytes
            ),
        });
    }
    Ok(stride)
}

fn verify_checksum(
    plugin: &str,
    expected: Option<&str>,
    bytes: &[u8],
    require_checksum: bool,
) -> Result<(), NativeError> {
    match expected {
        Some(expected) => {
            let actual = blake3::hash(bytes).to_hex().to_string();
            if actual.eq_ignore_ascii_case(expected) {
                Ok(())
            } else {
                Err(NativeError::Checksum(format!(
                    "plugin `{plugin}` expected {expected}, got {actual}"
                )))
            }
        }
        None if require_checksum => Err(NativeError::UnsignedPlugin(plugin.to_string())),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::resolve_native_entrypoint;
    use crate::native::NativeError;

    fn temp_root(label: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let unique = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "ninocut-native-unit-{}-{unique}-{label}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create temp root");
        root
    }

    #[test]
    fn rejects_entrypoints_that_escape_the_plugin_directory() {
        let root = temp_root("escape");
        fs::write(root.join("effect.dll"), b"fixture").expect("write fixture");

        for entrypoint in ["../effect.dll", "nested/../../effect.dll", "/etc/effect.dll"] {
            let error = resolve_native_entrypoint(&root, entrypoint)
                .expect_err("traversal must be rejected");
            assert_eq!(error.code(), "plugin.unsafe_path");
        }

        assert_eq!(
            resolve_native_entrypoint(&root, "effect.dll")
                .expect("inside path")
                .file_name()
                .and_then(|name| name.to_str()),
            Some("effect.dll")
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn reports_missing_files_as_io_errors() {
        let root = temp_root("missing");
        let error = resolve_native_entrypoint(&root, "absent.dll")
            .expect_err("missing file must fail");
        assert_eq!(error.code(), "plugin.io");
        assert!(matches!(error, NativeError::Io(_)));
        let _ = fs::remove_dir_all(root);
    }
}