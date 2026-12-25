//! Local plugin registry: atomic local/marketplace install, update, list,
//! enable/disable, and removal.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ninocut_core::NodeId;
use serde::{Deserialize, Serialize};

use crate::fsutil;
use crate::manifest::{
    blake3_hex, validate_skill_bytes, validate_skill_path, validate_version, validate_wasm_header,
    EffectMetadata, PluginManifest, MAX_METADATA_BYTES, MAX_SKILL_FILE_BYTES, MAX_SKILL_TOTAL_BYTES,
    PLUGIN_TYPE_EFFECT, PLUGIN_WASM_FILE,
};
use crate::ncx::{
    validate_ncx_asset_path, NcxPackage, MAX_NCX_ASSET_FILE_BYTES, MAX_NCX_ASSET_TOTAL_BYTES,
    MAX_NCX_ENTRIES, NCX_PACKAGE_FORMAT,
};
use crate::suite::validate_asset_filename;
use crate::{PluginError, PluginResult};

/// Subdirectory under the registry root that stores installed plugins.
pub const PLUGINS_DIR: &str = "plugins";
/// Metadata file copied into an installed plugin directory.
pub const METADATA_FILE: &str = "marketplace.json";
/// Installed record file inside an installed plugin directory.
pub const RECORD_FILE: &str = "installed.json";
/// Optional README file copied into an installed plugin directory.
pub const README_FILE: &str = "README.md";
/// Version recorded for local development installs without `--version`.
pub const DEFAULT_LOCAL_VERSION: &str = "0.0.0-local";
/// Maximum accepted WASM payload size.
pub const MAX_PLUGIN_WASM_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum accepted README size.
pub const MAX_README_BYTES: u64 = 1024 * 1024;
/// Maximum accepted installed-record size.
const MAX_RECORD_BYTES: u64 = 512 * 1024;

static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);

/// Installed plugin record persisted as `installed.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct InstalledRecord {
    pub id: String,
    pub version: String,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub repository: Option<String>,
    /// Release asset file name recorded for marketplace/suite installs;
    /// omitted for legacy local installs and records without an asset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    pub checksum: String,
    pub enabled: bool,
    #[serde(rename = "type")]
    pub plugin_type: String,
    pub effect: EffectMetadata,
    /// Skill file paths copied into the installed plugin directory; omitted
    /// when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    /// Provenance for plugins installed from a native `.ncx` package; omitted
    /// for legacy directory and marketplace WASM installs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<InstalledPackageRecord>,
}

/// `.ncx` package provenance recorded in `installed.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct InstalledPackageRecord {
    /// Package format identifier (`ninocut.ncx/v1`).
    pub format: String,
    /// Package semantic version (matches `InstalledRecord.version`).
    pub version: String,
    /// Optional effect semantic version declared by the package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect_version: Option<String>,
    /// BLAKE3 digest of the complete `.ncx` archive.
    pub checksum: String,
    /// SHA-256 digest of the complete `.ncx` archive.
    pub sha256: String,
    /// Safe `assets/...` paths extracted into the installed plugin
    /// directory; omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<String>,
}

/// An installed plugin with its validated metadata, record, and location.
#[derive(Debug, Clone, Serialize)]
pub struct InstalledPlugin {
    #[serde(flatten)]
    pub record: InstalledRecord,
    pub manifest: PluginManifest,
    pub path: PathBuf,
}

impl InstalledPlugin {
    #[must_use]
    pub fn enabled(&self) -> bool {
        self.record.enabled
    }

    #[must_use]
    pub fn id(&self) -> &str {
        &self.record.id
    }

    #[must_use]
    pub fn wasm_path(&self) -> PathBuf {
        self.path.join(PLUGIN_WASM_FILE)
    }

    /// Reads and validates installed plugin skill files in manifest order.
    pub fn read_skills(&self) -> PluginResult<Vec<(String, String)>> {
        let root = plugin_registry_root(&self.path).ok_or_else(|| {
            PluginError::UnsafePath(format!(
                "installed plugin path `{}` is not inside a plugin registry",
                self.path.display()
            ))
        })?;
        let skills = read_skill_files_from_dir(root, &self.path, &self.manifest)?;
        let mut entries = Vec::with_capacity(self.manifest.skills.len());
        for path in &self.manifest.skills {
            if let Some(bytes) = skills.get(path) {
                let text = String::from_utf8(bytes.clone()).map_err(|error| {
                    PluginError::invalid(format!("skill file `{path}` is not UTF-8: {error}"))
                })?;
                entries.push((path.clone(), text));
            }
        }
        Ok(entries)
    }

    /// Lists safe `assets/...` paths recorded for a `.ncx` install in
    /// deterministic order.
    #[must_use]
    pub fn assets(&self) -> &[String] {
        self.record
            .package
            .as_ref()
            .map(|package| package.assets.as_slice())
            .unwrap_or(&[])
    }

    /// Reads one recorded package asset, bounded to the installed package
    /// directory and rejecting symlinks/traversal/unrecorded paths.
    pub fn read_asset(&self, relative: &str) -> PluginResult<Vec<u8>> {
        validate_ncx_asset_path(relative)?;
        let package = self.record.package.as_ref().ok_or_else(|| {
            PluginError::NotFound(format!(
                "installed plugin `{}` has no native package assets",
                self.record.id
            ))
        })?;
        if !package.assets.iter().any(|asset| asset == relative) {
            return Err(PluginError::NotFound(format!(
                "asset `{relative}` is not recorded in installed plugin `{}`",
                self.record.id
            )));
        }
        let root = plugin_registry_root(&self.path).ok_or_else(|| {
            PluginError::UnsafePath(format!(
                "installed plugin path `{}` is not inside a plugin registry",
                self.path.display()
            ))
        })?;
        read_asset_file(root, &self.path, relative)
    }
}

/// Local registry rooted at a directory containing `plugins/`.
#[derive(Debug, Clone)]
pub struct PluginRegistry {
    root: PathBuf,
}

impl PluginRegistry {
    /// Opens or creates a registry at `root`.
    pub fn new(root: PathBuf) -> PluginResult<Self> {
        fsutil::ensure_root_dir(&root).map_err(map_fs_error)?;
        fsutil::ensure_contained_dir(&root, &root.join(PLUGINS_DIR)).map_err(map_fs_error)?;
        Ok(Self { root })
    }

    /// Opens an existing registry at `root` without creating directories.
    ///
    /// Intended for read-only inspection through
    /// [`list_metadata`](Self::list_metadata) and
    /// [`get_metadata`](Self::get_metadata). Use [`new`](Self::new) to open or
    /// create a registry for install, update, or removal.
    #[must_use]
    pub fn read_only(root: PathBuf) -> Self {
        Self { root }
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn plugins_dir(&self) -> PathBuf {
        self.root.join(PLUGINS_DIR)
    }

    fn plugin_dirs(&self) -> PluginResult<Vec<(String, PathBuf)>> {
        let plugins_dir = self.plugins_dir();
        if fsutil::existing_contained_dir(&self.root, &plugins_dir)
            .map_err(map_fs_error)?
            .is_none()
        {
            return Ok(Vec::new());
        }
        let mut entries = Vec::new();
        for entry in fs::read_dir(&plugins_dir)? {
            let entry = entry?;
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path)?;
            if fsutil::is_link_or_reparse(&metadata) {
                return Err(PluginError::UnsafePath(format!(
                    "plugin registry entry is a symbolic link, junction, or reparse point: {}",
                    path.display()
                )));
            }
            if !metadata.is_dir() {
                continue;
            }
            entries.push(path);
        }
        entries.sort();
        let mut plugins = Vec::with_capacity(entries.len());
        for path in entries {
            let id = path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| PluginError::invalid("plugin directory name is not UTF-8"))?
                .to_string();
            validate_id(&id)?;
            plugins.push((id, path));
        }
        Ok(plugins)
    }

    fn existing_plugin_dir(&self, id: &str) -> PluginResult<PathBuf> {
        validate_id(id)?;
        let path = self.plugins_dir().join(id);
        match fsutil::validate_contained_existing(&self.root, &path) {
            Ok(metadata) => {
                if metadata.is_dir() {
                    Ok(path)
                } else {
                    Err(PluginError::NotFound(id.to_string()))
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Err(PluginError::NotFound(id.to_string()))
            }
            Err(error) => Err(map_fs_error(error)),
        }
    }

    fn staging_dir(&self) -> PathBuf {
        self.root.join("staging")
    }

    fn fresh_stage_dir(&self, id: &str, tag: &str) -> PluginResult<PathBuf> {
        let staging = self.staging_dir();
        fsutil::ensure_contained_dir(&self.root, &staging).map_err(map_fs_error)?;
        let safe_id = safe_stage_id(id);
        for _ in 0..128 {
            let unique = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
            let candidate = staging.join(format!(
                "{tag}-{safe_id}-{}-{unique}",
                std::process::id()
            ));
            match fs::create_dir(&candidate) {
                Ok(()) => return Ok(candidate),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(PluginError::Io(error)),
            }
        }
        Err(PluginError::Io(io::Error::other(
            "cannot allocate a unique plugin staging directory",
        )))
    }

    fn fresh_staging_path(&self, id: &str, tag: &str) -> PluginResult<PathBuf> {
        let staging = self.staging_dir();
        fsutil::ensure_contained_dir(&self.root, &staging).map_err(map_fs_error)?;
        let safe_id = safe_stage_id(id);
        for _ in 0..128 {
            let unique = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
            let candidate = staging.join(format!(
                "{tag}-{safe_id}-{}-{unique}",
                std::process::id()
            ));
            match fs::symlink_metadata(&candidate) {
                Ok(_) => continue,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(candidate),
                Err(error) => return Err(PluginError::Io(error)),
            }
        }
        Err(PluginError::Io(io::Error::other(
            "cannot allocate a unique plugin staging path",
        )))
    }

    /// Lists installed plugins in deterministic id order.
    pub fn list(&self) -> PluginResult<Vec<InstalledPlugin>> {
        let mut plugins = Vec::new();
        for (id, path) in self.plugin_dirs()? {
            plugins.push(read_installed_plugin(&self.root, &path, &id)?);
        }
        plugins.sort_by(|left, right| left.record.id.cmp(&right.record.id));
        Ok(plugins)
    }

    /// Lists installed plugins in deterministic id order using only manifest
    /// metadata, installed records, and entrypoint file metadata.
    ///
    /// Unlike [`list`](Self::list), this does not read `plugin.wasm`, skill
    /// bodies, or package asset trees, so it is intended for read-only
    /// inspection rather than installation or rendering validation.
    pub fn list_metadata(&self) -> PluginResult<Vec<InstalledPlugin>> {
        let mut plugins = Vec::new();
        for (id, path) in self.plugin_dirs()? {
            plugins.push(read_installed_metadata_only(&self.root, &path, &id)?);
        }
        plugins.sort_by(|left, right| left.record.id.cmp(&right.record.id));
        Ok(plugins)
    }

    /// Returns one installed plugin by id after validating its files/checksum.
    pub fn get(&self, id: &str) -> PluginResult<InstalledPlugin> {
        let path = self.existing_plugin_dir(id)?;
        read_installed_plugin(&self.root, &path, id)
    }

    /// Returns one installed plugin by id using only manifest metadata,
    /// installed record, and entrypoint file metadata.
    ///
    /// Unlike [`get`](Self::get), this does not read `plugin.wasm`, skill
    /// bodies, or package asset trees.
    pub fn get_metadata(&self, id: &str) -> PluginResult<InstalledPlugin> {
        let path = self.existing_plugin_dir(id)?;
        read_installed_metadata_only(&self.root, &path, id)
    }

    /// Installs a local development plugin directory containing `marketplace.json`
    /// and `plugin.wasm` plus an optional `README.md`.
    pub fn install_local(
        &self,
        source: &Path,
        version: Option<&str>,
    ) -> PluginResult<InstalledPlugin> {
        let metadata = match fs::symlink_metadata(source) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(PluginError::NotFound(format!(
                    "plugin source directory `{}` does not exist",
                    source.display()
                )));
            }
            Err(error) => return Err(PluginError::Io(error)),
        };
        if fsutil::is_link_or_reparse(&metadata) {
            return Err(PluginError::UnsafePath(format!(
                "plugin source directory is a symbolic link, junction, or reparse point: {}",
                source.display()
            )));
        }
        if !metadata.is_dir() {
            return Err(PluginError::invalid(format!(
                "plugin source is not a directory: {}",
                source.display()
            )));
        }
        let metadata_path = source.join(METADATA_FILE);
        let metadata_bytes = read_source_file(&metadata_path, MAX_METADATA_BYTES, true)?
            .ok_or_else(|| PluginError::invalid("missing marketplace.json"))?;
        let metadata_text = String::from_utf8(metadata_bytes).map_err(|error| {
            PluginError::invalid(format!("marketplace.json is not UTF-8: {error}"))
        })?;
        let manifest = PluginManifest::from_json(&metadata_text)?;

        let wasm_path = source.join(PLUGIN_WASM_FILE);
        let wasm = read_source_file(&wasm_path, MAX_PLUGIN_WASM_BYTES, true)?
            .ok_or_else(|| PluginError::invalid("missing plugin.wasm"))?;

        let mut readme = None;
        for name in ["README.md", "readme.md"] {
            if let Some(bytes) = read_source_file(&source.join(name), MAX_README_BYTES, false)? {
                readme = Some(bytes);
                break;
            }
        }

        let skills = read_skill_files_from_dir(source, source, &manifest)?;
        let version = version.unwrap_or(DEFAULT_LOCAL_VERSION);
        validate_version(version)?;
        self.install_package(
            &manifest,
            &wasm,
            readme.as_deref(),
            &skills,
            version,
            None,
            None,
            None,
        )
    }

    /// Validates and installs a native `.ncx` package file atomically.
    ///
    /// The package wrapper manifest declares the package/effect semantic
    /// version; the recorded tag is `v<version>`. Package provenance
    /// (format, version, effect version, BLAKE3/SHA-256 archive checksums,
    /// assets) is stored in `installed.json`.
    pub fn install_ncx(&self, source: &Path) -> PluginResult<InstalledPlugin> {
        let package = NcxPackage::from_path(source)?;
        self.install_ncx_package(&package)
    }

    /// Atomically replaces an installed plugin from a native `.ncx` package,
    /// preserving its enabled state and rolling back on failure.
    pub fn update_ncx(&self, source: &Path) -> PluginResult<InstalledPlugin> {
        let package = NcxPackage::from_path(source)?;
        self.update_ncx_package(&package)
    }

    /// Validates and installs a native `.ncx` package atomically while
    /// recording marketplace repository/asset provenance in `installed.json`.
    pub fn install_ncx_package_with_provenance(
        &self,
        package: &NcxPackage,
        repository: Option<&str>,
        asset: Option<&str>,
    ) -> PluginResult<InstalledPlugin> {
        let package_record = package_record(package);
        let tag = package.tag();
        self.install_package_full(
            &package.manifest.plugin,
            &package.wasm,
            package.readme.as_deref(),
            &package.skills,
            &package.assets,
            Some(&package_record),
            package.version(),
            Some(tag.as_str()),
            repository,
            asset,
        )
    }

    /// Atomically replaces an installed plugin from a validated native `.ncx`
    /// package, preserving its enabled state, updating marketplace
    /// repository/asset provenance, and rolling back on failure.
    pub fn update_ncx_package_with_provenance(
        &self,
        package: &NcxPackage,
        repository: Option<&str>,
        asset: Option<&str>,
    ) -> PluginResult<InstalledPlugin> {
        let package_record = package_record(package);
        let tag = package.tag();
        self.update_package_full(
            &package.manifest.plugin,
            &package.wasm,
            package.readme.as_deref(),
            &package.skills,
            &package.assets,
            Some(&package_record),
            package.version(),
            Some(tag.as_str()),
            repository,
            asset,
        )
    }

    fn install_ncx_package(&self, package: &NcxPackage) -> PluginResult<InstalledPlugin> {
        self.install_ncx_package_with_provenance(package, None, None)
    }

    fn update_ncx_package(&self, package: &NcxPackage) -> PluginResult<InstalledPlugin> {
        self.update_ncx_package_with_provenance(package, None, None)
    }

    /// Installs prepared plugin bytes as a new installed plugin.
    pub fn install_from_bytes(
        &self,
        manifest: &PluginManifest,
        wasm: &[u8],
        version: &str,
        tag: Option<&str>,
        repository: Option<&str>,
    ) -> PluginResult<InstalledPlugin> {
        self.install_from_bytes_with_asset(manifest, wasm, version, tag, repository, None)
    }

    /// Installs prepared plugin bytes and records the marketplace release
    /// asset file name (for suite installs).
    pub fn install_from_bytes_with_asset(
        &self,
        manifest: &PluginManifest,
        wasm: &[u8],
        version: &str,
        tag: Option<&str>,
        repository: Option<&str>,
        asset: Option<&str>,
    ) -> PluginResult<InstalledPlugin> {
        self.install_from_bytes_with_asset_and_skills(
            manifest,
            wasm,
            version,
            tag,
            repository,
            asset,
            &BTreeMap::new(),
        )
    }

    /// Installs prepared plugin bytes and records the marketplace release
    /// asset file name plus validated plugin-shipped skill files.
    pub fn install_from_bytes_with_asset_and_skills(
        &self,
        manifest: &PluginManifest,
        wasm: &[u8],
        version: &str,
        tag: Option<&str>,
        repository: Option<&str>,
        asset: Option<&str>,
        skills: &BTreeMap<String, Vec<u8>>,
    ) -> PluginResult<InstalledPlugin> {
        self.install_package(
            manifest, wasm, None, skills, version, tag, repository, asset,
        )
    }

    fn install_package(
        &self,
        manifest: &PluginManifest,
        wasm: &[u8],
        readme: Option<&[u8]>,
        skills: &BTreeMap<String, Vec<u8>>,
        version: &str,
        tag: Option<&str>,
        repository: Option<&str>,
        asset: Option<&str>,
    ) -> PluginResult<InstalledPlugin> {
        self.install_package_full(
            manifest,
            wasm,
            readme,
            skills,
            &BTreeMap::new(),
            None,
            version,
            tag,
            repository,
            asset,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn install_package_full(
        &self,
        manifest: &PluginManifest,
        wasm: &[u8],
        readme: Option<&[u8]>,
        skills: &BTreeMap<String, Vec<u8>>,
        assets: &BTreeMap<String, Vec<u8>>,
        package: Option<&InstalledPackageRecord>,
        version: &str,
        tag: Option<&str>,
        repository: Option<&str>,
        asset: Option<&str>,
    ) -> PluginResult<InstalledPlugin> {
        manifest.validate()?;
        validate_id(&manifest.id)?;
        if manifest.plugin_type != PLUGIN_TYPE_EFFECT {
            return Err(PluginError::invalid("only effect plugins can be installed"));
        }
        validate_version(version)?;
        if let Some(asset) = asset {
            validate_asset_filename(asset)?;
        }
        validate_wasm_payload(wasm)?;
        validate_skill_payloads(manifest, skills)?;
        validate_asset_payloads(assets)?;
        if let Some(package) = package {
            validate_package_record(package, version, tag, assets)?;
        } else if !assets.is_empty() {
            return Err(PluginError::invalid(
                "package assets require native .ncx package provenance",
            ));
        }
        if let Some(readme) = readme {
            if readme.len() as u64 > MAX_README_BYTES {
                return Err(PluginError::invalid(format!(
                    "README of {} bytes exceeds the {MAX_README_BYTES} byte limit",
                    readme.len()
                )));
            }
            if package.is_some() {
                std::str::from_utf8(readme).map_err(|error| {
                    PluginError::invalid(format!("README.md is not valid UTF-8: {error}"))
                })?;
            }
        }
        let plugins_dir = self.plugins_dir();
        fsutil::ensure_contained_dir(&self.root, &plugins_dir).map_err(map_fs_error)?;
        let target = plugins_dir.join(&manifest.id);
        match fsutil::validate_contained_existing(&self.root, &target) {
            Ok(_) => return Err(PluginError::AlreadyInstalled(manifest.id.clone())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(map_fs_error(error)),
        }
        let checksum = blake3_hex(wasm);
        let record = InstalledRecord {
            id: manifest.id.clone(),
            version: version.to_string(),
            tag: tag.map(str::to_string),
            repository: repository.map(str::to_string),
            asset: asset.map(str::to_string),
            checksum: checksum.clone(),
            enabled: true,
            plugin_type: PLUGIN_TYPE_EFFECT.to_string(),
            effect: manifest.effect.clone(),
            skills: manifest.skills.clone(),
            package: package.cloned(),
        };
        let stage = self.fresh_stage_dir(&manifest.id, "install")?;
        let result = (|| -> PluginResult<InstalledPlugin> {
            write_package(&self.root, &stage, manifest, wasm, readme, skills, assets, &record)?;
            fsutil::rename_contained(&self.root, &stage, &target).map_err(|error| {
                map_rename_error(
                    error,
                    format!("cannot publish installed plugin `{}`: {error}", manifest.id),
                )
            })?;
            Ok(InstalledPlugin {
                record,
                manifest: manifest.clone(),
                path: target.clone(),
            })
        })();
        if result.is_err() {
            let _ = fsutil::remove_tree_contained(&self.root, &stage);
        }
        result
    }

    /// Atomically replaces installed plugin bytes, preserving the enabled
    /// state and existing tag/repository provenance when not provided.
    pub fn update_from_bytes(
        &self,
        manifest: &PluginManifest,
        wasm: &[u8],
        version: &str,
        tag: Option<&str>,
        repository: Option<&str>,
    ) -> PluginResult<InstalledPlugin> {
        self.update_from_bytes_with_asset(manifest, wasm, version, tag, repository, None)
    }

    /// Atomically replaces installed plugin bytes and records a marketplace
    /// release asset file name, preserving the enabled state and existing
    /// tag/repository/asset provenance when not provided.
    pub fn update_from_bytes_with_asset(
        &self,
        manifest: &PluginManifest,
        wasm: &[u8],
        version: &str,
        tag: Option<&str>,
        repository: Option<&str>,
        asset: Option<&str>,
    ) -> PluginResult<InstalledPlugin> {
        self.update_from_bytes_with_asset_and_skills(
            manifest,
            wasm,
            version,
            tag,
            repository,
            asset,
            &BTreeMap::new(),
        )
    }

    /// Atomically replaces installed plugin bytes, asset provenance, and
    /// plugin-shipped skill files while preserving the enabled state.
    pub fn update_from_bytes_with_asset_and_skills(
        &self,
        manifest: &PluginManifest,
        wasm: &[u8],
        version: &str,
        tag: Option<&str>,
        repository: Option<&str>,
        asset: Option<&str>,
        skills: &BTreeMap<String, Vec<u8>>,
    ) -> PluginResult<InstalledPlugin> {
        self.update_package_full(
            manifest,
            wasm,
            None,
            skills,
            &BTreeMap::new(),
            None,
            version,
            tag,
            repository,
            asset,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn update_package_full(
        &self,
        manifest: &PluginManifest,
        wasm: &[u8],
        readme: Option<&[u8]>,
        skills: &BTreeMap<String, Vec<u8>>,
        assets: &BTreeMap<String, Vec<u8>>,
        package: Option<&InstalledPackageRecord>,
        version: &str,
        tag: Option<&str>,
        repository: Option<&str>,
        asset: Option<&str>,
    ) -> PluginResult<InstalledPlugin> {
        manifest.validate()?;
        validate_id(&manifest.id)?;
        let existing = self.get(&manifest.id)?;
        validate_version(version)?;
        if let Some(asset) = asset {
            validate_asset_filename(asset)?;
        }
        validate_wasm_payload(wasm)?;
        validate_skill_payloads(manifest, skills)?;
        validate_asset_payloads(assets)?;
        if let Some(package) = package {
            validate_package_record(package, version, tag, assets)?;
        } else if !assets.is_empty() {
            return Err(PluginError::invalid(
                "package assets require native .ncx package provenance",
            ));
        }
        if let Some(readme) = readme {
            if readme.len() as u64 > MAX_README_BYTES {
                return Err(PluginError::invalid(format!(
                    "README of {} bytes exceeds the {MAX_README_BYTES} byte limit",
                    readme.len()
                )));
            }
            if package.is_some() {
                std::str::from_utf8(readme).map_err(|error| {
                    PluginError::invalid(format!("README.md is not valid UTF-8: {error}"))
                })?;
            }
        }
        let checksum = blake3_hex(wasm);
        let record = InstalledRecord {
            id: manifest.id.clone(),
            version: version.to_string(),
            tag: if package.is_some() {
                tag.map(str::to_string)
            } else {
                tag.map(str::to_string).or(existing.record.tag)
            },
            repository: if package.is_some() {
                repository.map(str::to_string)
            } else {
                repository
                    .map(str::to_string)
                    .or(existing.record.repository)
            },
            asset: if package.is_some() {
                asset.map(str::to_string)
            } else {
                asset.map(str::to_string).or(existing.record.asset)
            },
            checksum,
            enabled: existing.record.enabled,
            plugin_type: PLUGIN_TYPE_EFFECT.to_string(),
            effect: manifest.effect.clone(),
            skills: manifest.skills.clone(),
            package: package.cloned(),
        };
        let target = self.plugins_dir().join(&manifest.id);
        let stage = self.fresh_stage_dir(&manifest.id, "update")?;
        let backup = self.fresh_staging_path(&manifest.id, "backup")?;
        let result = (|| -> PluginResult<InstalledPlugin> {
            write_package(&self.root, &stage, manifest, wasm, readme, skills, assets, &record)?;
            fsutil::rename_contained(&self.root, &target, &backup).map_err(|error| {
                map_rename_error(
                    error,
                    format!("cannot stage installed plugin `{}`: {error}", manifest.id),
                )
            })?;
            if let Err(error) = fsutil::rename_contained(&self.root, &stage, &target) {
                let restore = fsutil::rename_contained(&self.root, &backup, &target);
                let _ = fsutil::remove_tree_contained(&self.root, &stage);
                let message = match restore {
                    Ok(()) => format!(
                        "cannot replace installed plugin `{}`: {error}; previous version restored",
                        manifest.id
                    ),
                    Err(restore_error) => format!(
                        "cannot replace installed plugin `{}`: {error}; rollback failed: {restore_error}",
                        manifest.id
                    ),
                };
                return Err(if error.kind() == io::ErrorKind::InvalidInput {
                    PluginError::UnsafePath(message)
                } else {
                    PluginError::Io(io::Error::new(error.kind(), message))
                });
            }
            let _ = fsutil::remove_tree_contained(&self.root, &backup);
            Ok(InstalledPlugin {
                record,
                manifest: manifest.clone(),
                path: target.clone(),
            })
        })();
        if result.is_err() {
            let _ = fsutil::remove_tree_contained(&self.root, &stage);
            let backup_exists = matches!(
                fs::symlink_metadata(&backup),
                Ok(metadata) if !fsutil::is_link_or_reparse(&metadata)
            );
            let target_exists = matches!(
                fs::symlink_metadata(&target),
                Ok(metadata) if !fsutil::is_link_or_reparse(&metadata)
            );
            if backup_exists && !target_exists {
                let _ = fsutil::rename_contained(&self.root, &backup, &target);
            }
        }
        result
    }

    /// Enables or disables an installed plugin by rewriting its record
    /// atomically.
    pub fn set_enabled(&self, id: &str, enabled: bool) -> PluginResult<InstalledPlugin> {
        let plugin = self.get(id)?;
        if plugin.record.enabled == enabled {
            return Ok(plugin);
        }
        let mut record = plugin.record.clone();
        record.enabled = enabled;
        let raw = serde_json::to_vec_pretty(&record).map_err(|error| {
            PluginError::invalid(format!("cannot serialize installed record: {error}"))
        })?;
        let record_path = plugin.path.join(RECORD_FILE);
        fsutil::write_atomic_contained(&self.root, &record_path, &raw).map_err(map_fs_error)?;
        Ok(InstalledPlugin {
            record,
            manifest: plugin.manifest,
            path: plugin.path,
        })
    }

    /// Atomically removes an installed plugin.
    pub fn remove(&self, id: &str) -> PluginResult<()> {
        let target = self.existing_plugin_dir(id)?;
        let trash = self.fresh_staging_path(id, "remove")?;
        fsutil::rename_contained(&self.root, &target, &trash).map_err(|error| {
            map_rename_error(
                error,
                format!("cannot remove installed plugin `{id}`: {error}"),
            )
        })?;
        if let Err(error) = fsutil::remove_tree_contained(&self.root, &trash) {
            let restore = fsutil::rename_contained(&self.root, &trash, &target);
            let message = match restore {
                Ok(()) => format!("cannot remove installed plugin `{id}`: {error}; restored"),
                Err(restore_error) => format!(
                    "cannot remove installed plugin `{id}`: {error}; restore failed: {restore_error}"
                ),
            };
            return Err(if error.kind() == io::ErrorKind::InvalidInput {
                PluginError::UnsafePath(message)
            } else {
                PluginError::Io(io::Error::new(error.kind(), message))
            });
        }
        Ok(())
    }
}

fn safe_stage_id(id: &str) -> String {
    id.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-') {
                character
            } else {
                '_'
            }
        })
        .collect()
}

fn map_fs_error(error: io::Error) -> PluginError {
    if error.kind() == io::ErrorKind::InvalidInput {
        PluginError::UnsafePath(error.to_string())
    } else {
        PluginError::Io(error)
    }
}

fn map_rename_error(error: io::Error, message: String) -> PluginError {
    if error.kind() == io::ErrorKind::InvalidInput {
        PluginError::UnsafePath(message)
    } else {
        PluginError::Io(io::Error::new(error.kind(), message))
    }
}

fn plugin_registry_root(plugin_path: &Path) -> Option<&Path> {
    let plugins_dir = plugin_path.parent()?;
    if plugins_dir.file_name()? != std::ffi::OsStr::new(PLUGINS_DIR) {
        return None;
    }
    plugins_dir.parent()
}

fn validate_id(id: &str) -> PluginResult<()> {
    NodeId::new(id)
        .map(|_| ())
        .map_err(|error| PluginError::invalid(format!("invalid plugin id `{id}`: {error}")))
}

fn validate_wasm_payload(wasm: &[u8]) -> PluginResult<()> {
    if wasm.len() as u64 > MAX_PLUGIN_WASM_BYTES {
        return Err(PluginError::invalid(format!(
            "plugin.wasm is {} bytes, above the {MAX_PLUGIN_WASM_BYTES} byte limit",
            wasm.len()
        )));
    }
    validate_wasm_header(wasm)
}

fn read_source_file(path: &Path, max_bytes: u64, required: bool) -> PluginResult<Option<Vec<u8>>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if required {
                return Err(PluginError::NotFound(format!(
                    "plugin source is missing `{}`",
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.display().to_string())
                )));
            }
            return Ok(None);
        }
        Err(error) => return Err(PluginError::Io(error)),
    };
    if fsutil::is_link_or_reparse(&metadata) {
        return Err(PluginError::UnsafePath(format!(
            "plugin source contains a symbolic link, junction, or reparse point: {}",
            path.display()
        )));
    }
    if !metadata.is_file() {
        return Err(PluginError::invalid(format!(
            "plugin source entry is not a regular file: {}",
            path.display()
        )));
    }
    if metadata.len() > max_bytes {
        return Err(PluginError::invalid(format!(
            "`{}` is {} bytes, above the {max_bytes} byte limit",
            path.display(),
            metadata.len()
        )));
    }
    let bytes = fs::read(path)?;
    if bytes.len() as u64 > max_bytes {
        return Err(PluginError::invalid(format!(
            "`{}` exceeds the {max_bytes} byte limit",
            path.display()
        )));
    }
    Ok(Some(bytes))
}

fn validate_skill_payloads(
    manifest: &PluginManifest,
    skills: &BTreeMap<String, Vec<u8>>,
) -> PluginResult<()> {
    for path in skills.keys() {
        if !manifest.skills.iter().any(|declared| declared == path) {
            return Err(PluginError::invalid(format!(
                "skill file `{path}` is not declared in marketplace.json"
            )));
        }
    }
    let mut total = 0u64;
    for path in &manifest.skills {
        let bytes = skills.get(path).ok_or_else(|| {
            PluginError::invalid(format!("missing plugin-shipped skill file `{path}`"))
        })?;
        validate_skill_bytes(path, bytes)?;
        total = total.checked_add(bytes.len() as u64).ok_or_else(|| {
            PluginError::invalid("plugin-shipped skill files exceed the total size limit")
        })?;
    }
    if total > MAX_SKILL_TOTAL_BYTES {
        return Err(PluginError::invalid(format!(
            "plugin-shipped skill files are {total} bytes, above the {MAX_SKILL_TOTAL_BYTES} byte total limit"
        )));
    }
    Ok(())
}

fn read_skill_files_from_dir(
    root: &Path,
    directory: &Path,
    manifest: &PluginManifest,
) -> PluginResult<BTreeMap<String, Vec<u8>>> {
    let mut files = BTreeMap::new();
    let mut total = 0u64;
    for path in &manifest.skills {
        validate_skill_path(path)?;
        let file_path = directory.join(path.as_str());
        let bytes = fsutil::read_contained_file_bounded(root, &file_path, MAX_SKILL_FILE_BYTES)
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => PluginError::NotFound(format!(
                    "plugin skill file `{path}` is missing"
                )),
                io::ErrorKind::InvalidInput => {
                    PluginError::UnsafePath(format!("{}: {error}", file_path.display()))
                }
                io::ErrorKind::InvalidData => PluginError::invalid(format!(
                    "`{}` exceeds the {MAX_SKILL_FILE_BYTES} byte limit",
                    file_path.display()
                )),
                _ => PluginError::Io(error),
            })?;
        validate_skill_bytes(path, &bytes)?;
        total = total.checked_add(bytes.len() as u64).ok_or_else(|| {
            PluginError::invalid("plugin-shipped skill files exceed the total size limit")
        })?;
        if total > MAX_SKILL_TOTAL_BYTES {
            return Err(PluginError::invalid(format!(
                "plugin-shipped skill files are {total} bytes, above the {MAX_SKILL_TOTAL_BYTES} byte total limit"
            )));
        }
        files.insert(path.clone(), bytes);
    }
    Ok(files)
}

fn package_record(package: &NcxPackage) -> InstalledPackageRecord {
    InstalledPackageRecord {
        format: NCX_PACKAGE_FORMAT.to_string(),
        version: package.manifest.version.clone(),
        effect_version: Some(package.effect_version().to_string()),
        checksum: package.package_blake3.clone(),
        sha256: package.package_sha256.clone(),
        assets: package.assets.keys().cloned().collect(),
    }
}

fn validate_hex_digest(label: &str, value: &str) -> PluginResult<()> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(PluginError::invalid(format!(
            "installed package {label} must be a 64-character hexadecimal digest"
        )));
    }
    Ok(())
}

fn validate_package_record_metadata(
    package: &InstalledPackageRecord,
    version: &str,
    tag: Option<&str>,
) -> PluginResult<()> {
    if package.format != NCX_PACKAGE_FORMAT {
        return Err(PluginError::IncompatiblePackage(format!(
            "unsupported installed package format `{}`, expected `{NCX_PACKAGE_FORMAT}`",
            package.format
        )));
    }
    if package.version != version {
        return Err(PluginError::invalid(format!(
            "installed package version `{}` does not match record version `{version}`",
            package.version
        )));
    }
    validate_version(&package.version)?;
    if let Some(effect_version) = &package.effect_version {
        validate_version(effect_version)?;
    }
    validate_hex_digest("checksum", &package.checksum)?;
    validate_hex_digest("sha256", &package.sha256)?;
    let expected_tag = format!("v{version}");
    if tag != Some(expected_tag.as_str()) {
        return Err(PluginError::invalid(format!(
            "installed package tag must be `{expected_tag}`"
        )));
    }
    let mut previous: Option<&str> = None;
    for asset in &package.assets {
        validate_ncx_asset_path(asset)?;
        if let Some(previous) = previous {
            if previous >= asset.as_str() {
                return Err(PluginError::invalid(
                    "installed package assets must be sorted and unique",
                ));
            }
        }
        previous = Some(asset.as_str());
    }
    Ok(())
}

fn validate_package_record(
    package: &InstalledPackageRecord,
    version: &str,
    tag: Option<&str>,
    assets: &BTreeMap<String, Vec<u8>>,
) -> PluginResult<()> {
    validate_package_record_metadata(package, version, tag)?;
    let keys: Vec<String> = assets.keys().cloned().collect();
    if package.assets != keys {
        return Err(PluginError::invalid(
            "installed package asset list does not match extracted assets",
        ));
    }
    Ok(())
}

fn validate_asset_payloads(assets: &BTreeMap<String, Vec<u8>>) -> PluginResult<()> {
    if assets.len() > MAX_NCX_ENTRIES {
        return Err(PluginError::PackageLimit(format!(
            "package lists {} assets, above the {MAX_NCX_ENTRIES} entry limit",
            assets.len()
        )));
    }
    let mut total = 0u64;
    for (path, bytes) in assets {
        validate_ncx_asset_path(path)?;
        if bytes.len() as u64 > MAX_NCX_ASSET_FILE_BYTES {
            return Err(PluginError::PackageLimit(format!(
                "asset `{path}` is {} bytes, above the {MAX_NCX_ASSET_FILE_BYTES} byte limit",
                bytes.len()
            )));
        }
        total = total.checked_add(bytes.len() as u64).ok_or_else(|| {
            PluginError::PackageLimit("package assets exceed the total size limit".to_string())
        })?;
    }
    if total > MAX_NCX_ASSET_TOTAL_BYTES {
        return Err(PluginError::PackageLimit(format!(
            "package assets total {total} bytes, above the {MAX_NCX_ASSET_TOTAL_BYTES} byte limit"
        )));
    }
    Ok(())
}

fn package_join(directory: &Path, relative: &str) -> PathBuf {
    let mut path = directory.to_path_buf();
    for component in relative.split('/') {
        path.push(component);
    }
    path
}

fn read_asset_file(root: &Path, directory: &Path, relative: &str) -> PluginResult<Vec<u8>> {
    validate_ncx_asset_path(relative)?;
    let path = package_join(directory, relative);
    fsutil::read_contained_file_bounded(root, &path, MAX_NCX_ASSET_FILE_BYTES)
        .map_err(|error| map_read_error(&path, error))
}

fn validate_installed_assets(
    root: &Path,
    directory: &Path,
    expected: &[String],
) -> PluginResult<()> {
    let assets_root = directory.join("assets");
    match fsutil::validate_contained_existing(root, &assets_root) {
        Ok(metadata) => {
            if !metadata.is_dir() {
                return Err(PluginError::invalid(format!(
                    "installed package assets path is not a directory: {}",
                    assets_root.display()
                )));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if expected.is_empty() {
                return Ok(());
            }
            return Err(PluginError::NotFound(format!(
                "installed package assets directory is missing: {}",
                assets_root.display()
            )));
        }
        Err(error) => return Err(map_fs_error(error)),
    }
    let mut actual = Vec::new();
    let mut total = 0u64;
    collect_installed_assets(root, &assets_root, "assets", &mut actual, &mut total)?;
    actual.sort();
    let mut expected_sorted = expected.to_vec();
    expected_sorted.sort();
    if actual != expected_sorted {
        return Err(PluginError::invalid(
            "installed package assets do not match installed.json",
        ));
    }
    Ok(())
}

fn collect_installed_assets(
    root: &Path,
    directory: &Path,
    prefix: &str,
    files: &mut Vec<String>,
    total: &mut u64,
) -> PluginResult<()> {
    let mut entries: Vec<fs::DirEntry> = fs::read_dir(directory)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let file_name = entry
            .file_name()
            .into_string()
            .map_err(|_| PluginError::invalid("installed asset file name is not UTF-8"))?;
        let relative = format!("{prefix}/{file_name}");
        validate_ncx_asset_path(&relative)?;
        let path = entry.path();
        let metadata = fsutil::validate_contained_existing(root, &path).map_err(|error| {
            if error.kind() == io::ErrorKind::InvalidInput {
                PluginError::UnsafePath(format!(
                    "installed asset path contains a symbolic link, junction, or reparse point: {}: {error}",
                    path.display()
                ))
            } else {
                map_fs_error(error)
            }
        })?;
        if metadata.is_dir() {
            collect_installed_assets(root, &path, &relative, files, total)?;
        } else if metadata.is_file() {
            if files.len() >= MAX_NCX_ENTRIES {
                return Err(PluginError::PackageLimit(format!(
                    "installed package has more than {MAX_NCX_ENTRIES} assets"
                )));
            }
            if metadata.len() > MAX_NCX_ASSET_FILE_BYTES {
                return Err(PluginError::PackageLimit(format!(
                    "installed asset `{relative}` is {} bytes, above the {MAX_NCX_ASSET_FILE_BYTES} byte limit",
                    metadata.len()
                )));
            }
            *total = total.checked_add(metadata.len()).ok_or_else(|| {
                PluginError::PackageLimit(
                    "installed package assets exceed the total size limit".to_string(),
                )
            })?;
            if *total > MAX_NCX_ASSET_TOTAL_BYTES {
                return Err(PluginError::PackageLimit(format!(
                    "installed package assets total {} bytes, above the {MAX_NCX_ASSET_TOTAL_BYTES} byte limit",
                    *total
                )));
            }
            files.push(relative);
        } else {
            return Err(PluginError::invalid(format!(
                "installed asset entry is not a regular file: {}",
                entry.path().display()
            )));
        }
    }
    Ok(())
}

fn write_package(
    root: &Path,
    directory: &Path,
    manifest: &PluginManifest,
    wasm: &[u8],
    readme: Option<&[u8]>,
    skills: &BTreeMap<String, Vec<u8>>,
    assets: &BTreeMap<String, Vec<u8>>,
    record: &InstalledRecord,
) -> PluginResult<()> {
    fsutil::ensure_contained_dir(root, directory).map_err(map_fs_error)?;
    let metadata_json = serde_json::to_vec_pretty(manifest).map_err(|error| {
        PluginError::invalid(format!("cannot serialize marketplace.json: {error}"))
    })?;
    fsutil::write_atomic_contained(root, &directory.join(METADATA_FILE), &metadata_json)
        .map_err(map_fs_error)?;
    fsutil::write_atomic_contained(root, &directory.join(PLUGIN_WASM_FILE), wasm)
        .map_err(map_fs_error)?;
    if let Some(readme) = readme {
        fsutil::write_atomic_contained(root, &directory.join(README_FILE), readme)
            .map_err(map_fs_error)?;
    }
    for path in &manifest.skills {
        let bytes = skills.get(path).ok_or_else(|| {
            PluginError::invalid(format!("missing plugin-shipped skill file `{path}`"))
        })?;
        let target = package_join(directory, path);
        fsutil::write_atomic_contained(root, &target, bytes).map_err(map_fs_error)?;
    }
    for (path, bytes) in assets {
        validate_ncx_asset_path(path)?;
        let target = package_join(directory, path);
        fsutil::write_atomic_contained(root, &target, bytes).map_err(map_fs_error)?;
    }
    let record_json = serde_json::to_vec_pretty(record).map_err(|error| {
        PluginError::invalid(format!("cannot serialize installed record: {error}"))
    })?;
    fsutil::write_atomic_contained(root, &directory.join(RECORD_FILE), &record_json)
        .map_err(map_fs_error)?;
    Ok(())
}

fn read_installed_metadata(
    root: &Path,
    path: &Path,
    expected_id: &str,
) -> PluginResult<(InstalledRecord, PluginManifest)> {
    let metadata_path = path.join(METADATA_FILE);
    let metadata_bytes = fsutil::read_contained_file_bounded(root, &metadata_path, MAX_METADATA_BYTES)
        .map_err(|error| map_read_error(&metadata_path, error))?;
    let metadata_text = String::from_utf8(metadata_bytes).map_err(|error| {
        PluginError::invalid(format!("installed marketplace.json is not UTF-8: {error}"))
    })?;
    let manifest = PluginManifest::from_json(&metadata_text)?;
    if manifest.id != expected_id {
        return Err(PluginError::invalid(format!(
            "installed metadata id `{}` does not match directory `{expected_id}`",
            manifest.id
        )));
    }
    let record_path = path.join(RECORD_FILE);
    let record_bytes = fsutil::read_contained_file_bounded(root, &record_path, MAX_RECORD_BYTES)
        .map_err(|error| map_read_error(&record_path, error))?;
    let record: InstalledRecord = serde_json::from_slice(&record_bytes)
        .map_err(|error| PluginError::invalid(format!("invalid installed record JSON: {error}")))?;
    if record.id != manifest.id {
        return Err(PluginError::invalid(format!(
            "installed record id `{}` does not match metadata id `{}`",
            record.id, manifest.id
        )));
    }
    if record.plugin_type != PLUGIN_TYPE_EFFECT || manifest.plugin_type != PLUGIN_TYPE_EFFECT {
        return Err(PluginError::invalid(
            "installed plugin is not an effect plugin",
        ));
    }
    if record.effect != manifest.effect {
        return Err(PluginError::invalid(
            "installed record effect metadata does not match marketplace.json",
        ));
    }
    if record.skills != manifest.skills {
        return Err(PluginError::invalid(
            "installed record skills do not match marketplace.json",
        ));
    }
    if let Some(package) = &record.package {
        validate_package_record_metadata(package, &record.version, record.tag.as_deref())?;
    }
    Ok((record, manifest))
}

fn read_installed_plugin(
    root: &Path,
    path: &Path,
    expected_id: &str,
) -> PluginResult<InstalledPlugin> {
    let (record, manifest) = read_installed_metadata(root, path, expected_id)?;
    if let Some(package) = &record.package {
        validate_installed_assets(root, path, &package.assets)?;
    }
    let _ = read_skill_files_from_dir(root, path, &manifest)?;
    if let Some(asset) = &record.asset {
        validate_asset_filename(asset)?;
    }
    validate_version(&record.version)?;
    let wasm_path = path.join(PLUGIN_WASM_FILE);
    let wasm = fsutil::read_contained_file_bounded(root, &wasm_path, MAX_PLUGIN_WASM_BYTES)
        .map_err(|error| map_read_error(&wasm_path, error))?;
    validate_wasm_header(&wasm)?;
    let actual = blake3_hex(&wasm);
    if !actual.eq_ignore_ascii_case(&record.checksum) {
        return Err(PluginError::Checksum(format!(
            "installed plugin `{expected_id}` expected {}, got {actual}",
            record.checksum
        )));
    }
    Ok(InstalledPlugin {
        record,
        manifest,
        path: path.to_path_buf(),
    })
}

fn read_installed_metadata_only(
    root: &Path,
    path: &Path,
    expected_id: &str,
) -> PluginResult<InstalledPlugin> {
    let (record, manifest) = read_installed_metadata(root, path, expected_id)?;
    if let Some(asset) = &record.asset {
        validate_asset_filename(asset)?;
    }
    validate_version(&record.version)?;
    if record.checksum.len() != 64 || !record.checksum.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(PluginError::Checksum(format!(
            "installed plugin `{expected_id}` has malformed checksum `{}`",
            record.checksum
        )));
    }
    let wasm_path = path.join(PLUGIN_WASM_FILE);
    let _ = fsutil::regular_contained_file_metadata_bounded(root, &wasm_path, MAX_PLUGIN_WASM_BYTES)
        .map_err(|error| map_read_error(&wasm_path, error))?;
    Ok(InstalledPlugin {
        record,
        manifest,
        path: path.to_path_buf(),
    })
}

fn map_read_error(path: &Path, error: io::Error) -> PluginError {
    match error.kind() {
        io::ErrorKind::NotFound => PluginError::NotFound(path.display().to_string()),
        io::ErrorKind::InvalidInput => {
            PluginError::UnsafePath(format!("{}: {error}", path.display()))
        }
        io::ErrorKind::InvalidData => PluginError::PackageLimit(format!("{}: {error}", path.display())),
        _ => PluginError::Io(error),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{PluginRegistry, DEFAULT_LOCAL_VERSION};
    use crate::manifest::{
        validate_wasm_header, EffectMetadata, PluginManifest, PLUGIN_SCHEMA,
    };

    fn unique_root(label: &str) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let unique = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "ninocut-plugins-unit-{}-{unique}-{label}",
            std::process::id()
        ))
    }

    fn sample_manifest(id: &str) -> PluginManifest {
        PluginManifest {
            schema: PLUGIN_SCHEMA.to_string(),
            id: id.to_string(),
            name: "Test Effect".to_string(),
            plugin_type: "effect".to_string(),
            description: String::new(),
            author: String::new(),
            license: "MIT".to_string(),
            skills: Vec::new(),
            effect: EffectMetadata {
                name: "Test Effect".to_string(),
                description: String::new(),
                media: crate::manifest::EffectMedia::Image,
                state_bytes: 0,
                fuel_limit: None,
                params: Vec::new(),
                inputs: Vec::new(),
                output: None,
                presets: Vec::new(),
            },
        }
    }

    const WASM: &[u8] = b"\0asm\x01\0\0\0";

    #[test]
    fn installs_updates_preserves_enabled_and_removes() {
        let root = unique_root("lifecycle");
        let source = root.join("source");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("plugin.wasm"), WASM).unwrap();
        std::fs::write(
            source.join("marketplace.json"),
            serde_json::to_string_pretty(&sample_manifest("com.example.test")).unwrap(),
        )
        .unwrap();
        std::fs::write(source.join("README.md"), "hello").unwrap();

        let registry = PluginRegistry::new(root.join("registry")).unwrap();
        let installed = registry.install_local(&source, None).unwrap();
        assert!(installed.record.enabled);
        assert_eq!(installed.record.version, DEFAULT_LOCAL_VERSION);
        assert!(validate_wasm_header(WASM).is_ok());
        assert!(registry.list().unwrap().len() == 1);

        let disabled = registry.set_enabled("com.example.test", false).unwrap();
        assert!(!disabled.record.enabled);
        let updated = registry
            .update_from_bytes(
                &sample_manifest("com.example.test"),
                b"\0asm\x01\0\0\0\x01",
                "1.2.3",
                Some("v1.2.3"),
                Some("https://github.com/acme/test"),
            )
            .unwrap();
        assert!(!updated.record.enabled);
        assert_eq!(updated.record.version, "1.2.3");
        assert_eq!(updated.record.tag.as_deref(), Some("v1.2.3"));
        assert!(registry.get("com.example.test").unwrap().record.enabled == false);
        assert_eq!(registry.list().unwrap()[0].record.version, "1.2.3");

        registry.remove("com.example.test").unwrap();
        assert!(registry.list().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_invalid_wasm_checksum_tampering_and_duplicates() {
        let root = unique_root("reject");
        let source = root.join("source");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("plugin.wasm"), WASM).unwrap();
        std::fs::write(
            source.join("marketplace.json"),
            serde_json::to_string_pretty(&sample_manifest("com.example.test")).unwrap(),
        )
        .unwrap();
        let registry = PluginRegistry::new(root.join("registry")).unwrap();
        registry.install_local(&source, Some("1.0.0")).unwrap();
        let duplicate = registry.install_local(&source, Some("1.0.0")).unwrap_err();
        assert_eq!(duplicate.code(), "plugin.already_installed");
        let installed = registry.get("com.example.test").unwrap();
        std::fs::write(installed.path.join("plugin.wasm"), b"\0asm\x01\0\0\0x").unwrap();
        let error = registry.get("com.example.test").unwrap_err();
        assert_eq!(error.code(), "plugin.checksum");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_symlinked_source_files() {
        let root = unique_root("symlink");
        let source = root.join("source");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(root.join("real.wasm"), WASM).unwrap();
        std::fs::write(
            source.join("marketplace.json"),
            serde_json::to_string_pretty(&sample_manifest("com.example.test")).unwrap(),
        )
        .unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("real.wasm"), source.join("plugin.wasm")).unwrap();
            let registry = PluginRegistry::new(root.join("registry")).unwrap();
            let error = registry.install_local(&source, None).unwrap_err();
            assert_eq!(error.code(), "plugin.unsafe_path");
        }
        let _ = std::fs::remove_dir_all(root);
    }
}
